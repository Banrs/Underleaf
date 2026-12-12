//! One actor per open project.
//!
//! - Each session runs its actor on its own named OS thread, `texlocal-session-<id>`, with `block_on` on the
//!   shared runtime, so a slow session never holds up another.
//! - Handlers are synchronous and may block on disk on purpose: the thread is the session's own, so only that
//!   session waits.
//! - Timers are entries in a map of deadlines that the run loop sleeps until, not tasks, so stopping a session
//!   leaves none behind.
//! - An actor never awaits another actor or the events hub: it sends and moves on.
//! - History jobs run on the session's `texlocal-history` thread and never wait on the actor; when done they
//!   only send.
//! - `runtime_gone` resolves when the runtime shuts down and drops the task holding its sender, so the actor
//!   returns instead of waiting on a runtime that will never wake it.
//! - A `Reply` answers on drop if nothing answered it: the `ACTOR` thread-local tells a session that stopped
//!   by panicking on its own thread from a side job that failed, and a reply dropped without a panic means the
//!   session is gone.

mod actor;
mod agent;
mod agent_edits;
mod bibliography;
mod build;
mod comments;
mod document;
mod documents;
mod edits;
mod files;
mod git;
mod history;
mod live;
mod navigate;
mod scans;
mod state;
mod tagging;
mod watch;
mod zipchanges;

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::{Entry, VacantEntry};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;
use serde_json::{Value, json};
use texlocal_latex::logparse::LogItem;
use texlocal_latex::project::{Analysis, Scan};
use texlocal_latex::syntax::{SourceDocument, TextEdit};
use tokio::sync::{mpsc, oneshot};

use crate::compile::CompileResult;
use crate::events::{Hub, Listener, Replied, Said};
use crate::service::Service;
use crate::settings::UiState;
use crate::{CoreError, lock, messages, paths};

use actor::OpenProject;
pub(crate) use actor::Session;
pub use build::Compiler;
pub use document::Document;
use documents::{Docs, Shared};
pub(crate) use edits::DocumentEdits;
pub use scans::SEARCH_MAX;
pub(crate) use state::SessionSection;
#[cfg(test)]
pub(crate) use state::{Lifecycle, Stopped};
use watch::Change;

pub use crate::paths::Project;
pub use crate::texpresso::{LiveEvent, LiveRun, Preview, RunEnd, Sink};

pub(crate) enum Msg {
    Edited {
        doc: u64,
        version: u64,
        edit: TextEdit,
    },
    Selected {
        doc: u64,
        caret: usize,
    },
    Command(Session, Reply),
    BuildDone(Result<CompileResult, CoreError>),
    Cleaned(Result<(), CoreError>),
    Symbols {
        seq: u64,
        edits: u64,
        result: Result<Box<(Scan, Vec<LogItem>, Analysis)>, CoreError>,
    },
    Live(u64, LiveEvent),
    Fs(Vec<Change>),
    Snapshotted(OnActor),
}

pub(crate) type OnActor = Box<dyn FnOnce(&mut actor::Actor) + Send>;

pub(crate) struct Reply(Option<Asker>);

/// Who a reply goes to: the app's listener, by the id it asked with, or a caller inside the process waiting on it.
enum Asker {
    Listener(u64, std::sync::mpsc::Sender<Said>),
    Caller(oneshot::Sender<Result<Value, CoreError>>),
}

impl Reply {
    /// Whether an agent asked: `Sessions::ask` is an agent's only way in, and nothing else makes a caller.
    pub(crate) fn asked_by_agent(&self) -> bool {
        matches!(self.0, Some(Asker::Caller(_)))
    }

    pub fn send(mut self, answer: Result<Value, CoreError>) {
        self.answer(answer);
    }

    fn answer(&mut self, answer: Result<Value, CoreError>) {
        match self.0.take() {
            Some(Asker::Listener(id, queue)) => {
                let answer = answer.into();
                let _ = queue.send(Said::Reply(Replied { id, answer }));
            }
            Some(Asker::Caller(caller)) => {
                let _ = caller.send(answer);
            }
            None => {}
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if self.0.is_none() {
            return;
        }
        self.answer(Err(match std::thread::panicking() {
            true if ACTOR.get() => stopped(),
            true => failed(),
            false => gone(),
        }));
    }
}

thread_local! {
    static ACTOR: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct Pending<T>(Reply, PhantomData<fn(T)>);

impl<T: Serialize> Pending<T> {
    pub fn new(reply: Reply) -> Self {
        Self(reply, PhantomData)
    }

    pub fn send(self, result: Result<T, CoreError>) {
        self.0.send(result.map(|value| json!(value)));
    }

    pub fn spawn(self, work: impl FnOnce() -> Result<T, CoreError> + Send + 'static)
    where
        T: 'static,
    {
        tokio::task::spawn_blocking(move || self.send(work()));
    }
}

pub(crate) fn stopped() -> CoreError {
    CoreError::internal(messages::session_stopped())
}

fn failed() -> CoreError {
    CoreError::internal(messages::went_wrong())
}

fn gone() -> CoreError {
    CoreError::not_found(messages::no_such_session())
}

struct Open {
    tx: mpsc::UnboundedSender<Msg>,
    docs: Shared,
    opens: Arc<AtomicU64>,
    // The project's name and folder, once its session has opened.
    about: Arc<OnceLock<ProjectOpen>>,
}

impl Open {
    fn send(&self, request: Session, reply: Reply) {
        // The session shows only the last file asked for, whether by the app or an agent.
        if matches!(request, Session::Open(..)) {
            self.opens.fetch_add(1, Ordering::Relaxed);
        }
        drop(self.tx.send(Msg::Command(request, reply)));
    }
}

/// A project open in a session.
#[derive(Clone, Debug)]
pub struct ProjectOpen {
    pub session: u64,
    pub name: String,
    pub root: PathBuf,
}

pub struct Sessions {
    service: Arc<Service>,
    hub: Hub,
    compiler: Arc<dyn Compiler>,
    preview: Arc<dyn Preview>,
    watch: bool,
    open: Mutex<HashMap<u64, Open>>,
}

impl Sessions {
    pub fn new(service: Arc<Service>, listener: Listener) -> Self {
        let compiler = Arc::new(Arc::clone(&service));
        let preview = Arc::clone(&service.texpresso);
        Self::with_compiler(service, compiler, preview, true, listener)
    }

    pub fn with_compiler(
        service: Arc<Service>,
        compiler: Arc<dyn Compiler>,
        preview: Arc<dyn Preview>,
        watch: bool,
        listener: Listener,
    ) -> Self {
        let hub = Hub::new(listener);
        let _ = service.hub.set(hub.queue.clone());
        // Before TeX is looked for, so the agents are always published first.
        service.publish_agents();
        service.publish_updates();
        tokio::spawn(service.call("CheckTex", json!({})));
        Self {
            service,
            hub,
            compiler,
            preview,
            watch,
            open: Mutex::default(),
        }
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    pub fn log_panics(&self) {
        self.hub.log_panics();
    }

    pub fn document(&self, session: u64, path: &str) -> Option<Document> {
        let path = paths::rel_key(path).ok()?;
        let docs = Arc::clone(&lock(&self.open).get(&session)?.docs);
        let document = lock(&docs).get(&path).cloned()?;
        document.with(SourceDocument::reset_typing);
        Some(document)
    }

    pub fn send(&self, id: u64, command: &str, args: Value) {
        let (call, reply) = (self.service.call(command, args), self.reply(id));
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || reply.send(runtime.block_on(call)));
    }

    pub fn send_to(self: &Arc<Self>, id: u64, session: u64, command: &str, args: Value) {
        let reply = self.reply(id);
        let request = match Session::parse(command, args) {
            Ok(request) => request,
            Err(err) => return reply.send(Err(err)),
        };
        match lock(&self.open).entry(session) {
            Entry::Occupied(open) => open.get().send(request, reply),
            Entry::Vacant(entry) => match request {
                Session::OpenProject(opening) => self.open(entry, opening, Pending::new(reply)),
                Session::CloseProject(_) => Pending::new(reply).send(Ok(true)),
                _ => reply.send(Err(gone())),
            },
        }
    }

    /// Sends a request to an open session and answers with its reply, which doesn't reach the app's listener. A
    /// session's events and sections still do, so the app shows what the request changed.
    pub fn ask(
        &self,
        session: u64,
        command: &str,
        args: Value,
    ) -> impl Future<Output = Result<Value, CoreError>> + Send + use<> {
        let (caller, answer) = oneshot::channel();
        let reply = Reply(Some(Asker::Caller(caller)));
        match Session::parse(command, args) {
            Ok(request) if let Some(refused) = request.refused_to_agents() => {
                reply.send(Err(refused));
            }
            Ok(request) => match lock(&self.open).get(&session) {
                Some(open) => open.send(request, reply),
                None => reply.send(Err(gone())),
            },
            Err(err) => reply.send(Err(err)),
        }
        async move { answer.await.unwrap_or_else(|_| Err(gone())) }
    }

    /// The projects open now, by session.
    pub fn open_projects(&self) -> Vec<ProjectOpen> {
        let open = lock(&self.open);
        let mut projects: Vec<ProjectOpen> = (open.values())
            .filter_map(|open| open.about.get().cloned())
            .collect();
        projects.sort_unstable_by_key(|project| project.session);
        projects
    }

    pub fn refuse(&self, id: u64, error: CoreError) {
        self.reply(id).send(Err(error));
    }

    fn reply(&self, id: u64) -> Reply {
        Reply(Some(Asker::Listener(id, self.hub.queue.clone())))
    }

    fn open(
        self: &Arc<Self>,
        entry: VacantEntry<'_, u64, Open>,
        opening: OpenProject,
        reply: Pending<UiState>,
    ) {
        let session = *entry.key();
        let (tx, rx) = mpsc::unbounded_channel();
        let docs = Docs::default();
        let about = Arc::new(OnceLock::new());
        entry.insert(Open {
            tx: tx.clone(),
            docs: docs.shared(),
            opens: Arc::clone(&docs.opens),
            about: Arc::clone(&about),
        });
        let (sessions, runtime) = (Arc::clone(self), tokio::runtime::Handle::current());
        let (mut alive, runtime_gone) = oneshot::channel::<()>();
        runtime.spawn(async move { alive.closed().await });
        std::thread::Builder::new()
            .name(format!("texlocal-session-{session}"))
            .spawn(move || {
                ACTOR.set(true);
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let _entered = runtime.enter();
                    match actor::Actor::new(&sessions, session, opening, docs, tx.clone()) {
                        Ok((actor, ui)) => {
                            let project = &actor.core.project;
                            let _ = about.set(ProjectOpen {
                                session,
                                name: project.name(),
                                root: crate::projects::real_path(&project.root),
                            });
                            reply.send(Ok(ui));
                            runtime.block_on(actor.run(rx, runtime_gone));
                        }
                        Err(err) => reply.send(Err(err)),
                    }
                }));
                let mut open = lock(&sessions.open);
                if open
                    .get(&session)
                    .is_some_and(|open| open.tx.same_channel(&tx))
                {
                    open.remove(&session);
                }
            })
            .expect("the session's thread starts");
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{Sender, channel};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::build::{Compiling, Fut};
    use super::*;
    use crate::process::Tree;
    use crate::projects::History;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_background_reply_answers_once_even_when_its_work_panics() {
        let (queue, replies) = channel();
        let reply = |id| Pending::<u32>::new(Reply(Some(Asker::Listener(id, queue.clone()))));
        reply(1).spawn(|| Ok(42));
        reply(2).spawn(|| panic!("background work panics"));
        let mut answers = HashMap::new();
        for _ in 0..2 {
            let Said::Reply(reply) = replies.recv_timeout(Duration::from_secs(10)).unwrap() else {
                panic!("expected a reply");
            };
            assert!(answers.insert(reply.id, json!(reply.answer)).is_none());
        }
        assert_eq!(answers[&1], json!({ "type": "ok", "value": 42 }));
        assert_eq!(answers[&2]["value"]["message"]["id"], "went_wrong");
        drop(queue);
        assert!(replies.recv_timeout(Duration::from_secs(10)).is_err());
    }

    struct Panics;

    impl Compiler for Panics {
        fn compile(&self, _: Project, _: bool) -> Compiling {
            panic!("the test compiler panics")
        }

        fn clean(&self, _: PathBuf) -> Fut<Result<(), CoreError>> {
            panic!("the test compiler panics")
        }
    }

    #[derive(Default)]
    struct Holds {
        builds: AtomicUsize,
        done: Arc<Notify>,
    }

    impl Compiler for Holds {
        fn compile(&self, _: Project, _: bool) -> Compiling {
            self.builds.fetch_add(1, Ordering::Relaxed);
            let done = Arc::clone(&self.done);
            let build = async move {
                done.notified().await;
                Ok(CompileResult::default())
            };
            (Tree::default(), Box::pin(build))
        }

        fn clean(&self, _: PathBuf) -> Fut<Result<(), CoreError>> {
            Box::pin(async { Ok(()) })
        }
    }

    type Heard = std::sync::mpsc::Receiver<Value>;

    pub(super) async fn panicking() -> (Arc<Sessions>, Heard, tempfile::TempDir) {
        compiling_with(Arc::new(Panics)).await
    }

    async fn compiling_with(
        compiler: Arc<dyn Compiler>,
    ) -> (Arc<Sessions>, Heard, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let service = Arc::new(Service::new(dir.path().into(), dir.path().into(), None));
        let made = json!({ "name": "P", "template": "blank" });
        service.call("CreateProject", made).await.unwrap();
        let (tx, heard) = channel();
        let tx = Mutex::new(tx);
        let listener = Box::new(move |said: String| {
            let _ = lock(&tx).send(serde_json::from_str(&said).unwrap());
        });
        let preview = Arc::clone(&service.texpresso);
        let sessions = Sessions::with_compiler(service, compiler, preview, false, listener);
        (Arc::new(sessions), heard, dir)
    }

    fn heard_within(
        heard: &Heard,
        wait: Duration,
        matching: impl Fn(&Value) -> bool,
    ) -> Option<Value> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let said = heard.recv_timeout(left).ok()?;
            if matching(&said) {
                return Some(said);
            }
        }
    }

    fn replied_within(heard: &Heard, id: u64, wait: Duration) -> Option<Result<Value, Value>> {
        let replied = |said: &Value| said["type"] == "reply" && said["value"]["id"] == id;
        let mut answer = heard_within(heard, wait, replied)?["value"]["answer"].take();
        let value = answer["value"].take();
        Some(if answer["type"] == "ok" {
            Ok(value)
        } else {
            Err(value)
        })
    }

    fn replied(heard: &Heard, id: u64) -> Result<Value, Value> {
        replied_within(heard, id, Duration::from_secs(10)).expect("a reply")
    }

    fn hold_history(sessions: &Sessions) -> Sender<()> {
        let (release, held) = channel::<()>();
        let project = sessions.service.project("P").unwrap();
        let hold = Box::new(move |_: &History| {
            let _ = held.recv();
        });
        sessions.service.history(&project).send(hold).unwrap();
        release
    }

    type Held = (Arc<Sessions>, Heard, tempfile::TempDir, Sender<()>);

    async fn replacing_while_the_history_is_held() -> Held {
        let (sessions, heard, dir) = panicking().await;
        fs::write(dir.path().join("P/ch.tex"), "cat\n").unwrap();
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        replied(&heard, 0).unwrap();
        let release = hold_history(&sessions);
        let replace =
            json!({ "query": "cat", "replacement": "dog", "matchCase": false, "wholeWord": false });
        sessions.send_to(1, 1, "Replace", replace);
        (sessions, heard, dir, release)
    }

    fn chapter(dir: &tempfile::TempDir) -> String {
        fs::read_to_string(dir.path().join("P/ch.tex")).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_merge_cannot_remove_a_different_work_written_during_the_snapshot() {
        let (sessions, heard, dir) = panicking().await;
        let file = dir.path().join("P/refs.bib");
        let bib = "@book{a,title={Notes},doi={10.1/a}}\n@book{b,title={Notes},doi={10.1/a}}\n";
        fs::write(&file, bib).unwrap();
        sessions.send_to(
            0,
            1,
            "OpenProject",
            json!({ "id": "P", "autoCompile": false }),
        );
        replied(&heard, 0).unwrap();
        let release = hold_history(&sessions);
        let fix = json!({"type":"merge", "value":{"remove":"b","keep":"a"}});
        let merge = sessions.ask(1, "ApplyTidyFix", json!({ "fix": fix }));
        sessions.ask(1, "ProjectSummary", json!({})).await.unwrap();
        let changed = bib.replacen("10.1/a", "10.1/b", 1);
        fs::write(&file, &changed).unwrap();
        drop(release);
        assert_eq!(merge.await.unwrap_err().kind, crate::ErrorKind::Conflict);
        assert_eq!(fs::read_to_string(file).unwrap(), changed);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn typing_during_an_agents_snapshot_cannot_be_overwritten_by_its_write() {
        let (sessions, heard, dir) = panicking().await;
        sessions.send_to(
            0,
            1,
            "OpenProject",
            json!({ "id": "P", "autoCompile": false }),
        );
        replied(&heard, 0).unwrap();
        let doc = sessions.document(1, "main.tex").unwrap();
        let release = hold_history(&sessions);
        let write = sessions.ask(
            1,
            "WriteText",
            json!({ "path": "main.tex", "text": "from agent" }),
        );
        // The session has received the write and is waiting for the snapshot.
        sessions.ask(1, "ProjectSummary", json!({})).await.unwrap();
        doc.edit(0, 0, "% still typing\n", None, false).unwrap();
        drop(release);
        assert_eq!(write.await.unwrap_err().kind, crate::ErrorKind::Conflict);
        sessions.send_to(1, 1, "Save", json!({ "reporting": true }));
        assert_eq!(replied(&heard, 1), Ok(json!(true)));
        let saved = fs::read_to_string(dir.path().join("P/main.tex")).unwrap();
        assert!(saved.starts_with("% still typing\n"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn typing_during_an_agents_snapshot_cannot_be_overwritten_by_its_restore() {
        let (sessions, heard, dir) = panicking().await;
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        replied(&heard, 0).unwrap();
        let doc = sessions.document(1, "main.tex").unwrap();
        sessions.send_to(1, 1, "SaveVersion", json!({ "name": "Draft" }));
        let version = replied(&heard, 1).unwrap()["id"].clone();
        doc.edit(0, 0, "later\n", None, false).unwrap();
        sessions.send_to(2, 1, "Save", json!({ "reporting": true }));
        assert_eq!(replied(&heard, 2), Ok(json!(true)));
        let release = hold_history(&sessions);
        let restore = sessions.ask(1, "RestoreVersion", json!({ "id": version }));
        // The session has received the restore and is waiting for the snapshot.
        sessions.ask(1, "ProjectSummary", json!({})).await.unwrap();
        doc.edit(0, 0, "% still typing\n", None, false).unwrap();
        drop(release);
        assert_eq!(restore.await.unwrap_err().kind, crate::ErrorKind::Conflict);
        sessions.send_to(3, 1, "Save", json!({ "reporting": true }));
        assert_eq!(replied(&heard, 3), Ok(json!(true)));
        let saved = fs::read_to_string(dir.path().join("P/main.tex")).unwrap();
        assert!(saved.starts_with("% still typing\n"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_clean_close_records_its_last_save_before_the_next_open() {
        let (sessions, heard, _dir) = panicking().await;
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open.clone());
        replied(&heard, 0).unwrap();
        sessions.ask(1, "ListVersions", json!({})).await.unwrap();
        let release = hold_history(&sessions);
        sessions
            .document(1, "main.tex")
            .unwrap()
            .edit(0, 0, "% mine\n", None, false)
            .unwrap();
        sessions.send_to(1, 1, "CloseProject", json!({}));
        let closing = |said: &Value| said["value"]["event"]["value"]["value"]["type"] == "closing";
        heard_within(&heard, Duration::from_secs(10), closing).expect("closing");
        drop(release);
        assert_eq!(replied(&heard, 1), Ok(json!(true)));
        sessions.send_to(2, 2, "OpenProject", open);
        replied(&heard, 2).unwrap();
        let versions = sessions.ask(2, "ListVersions", json!({})).await.unwrap();
        assert!(
            !versions
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["reason"] == "whileClosed"),
            "{versions}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_panicking_compiler_fails_every_pending_command() {
        let (sessions, heard, _dir) = panicking().await;
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        let pending = [
            ("Compile", json!({})),
            ("Save", json!({ "reporting": true })),
            (
                "Search",
                json!({ "query": "x", "matchCase": false, "wholeWord": false }),
            ),
            ("Clean", json!({})),
        ];
        for (id, (command, args)) in (1..).zip(pending) {
            sessions.send_to(id, 1, command, args);
        }
        assert!(replied(&heard, 0).unwrap().is_object());
        for id in 1..=4 {
            let refused = replied(&heard, id).unwrap_err();
            assert_eq!(refused["message"]["id"], "session_stopped", "{refused}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_panic_beside_a_session_fails_only_what_it_was_doing() {
        let (sessions, heard, _dir) = panicking().await;
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        replied(&heard, 0).unwrap();
        let (project, reply) = (sessions.service.project("P").unwrap(), sessions.reply(1));
        let job = Box::new(move |_: &History| {
            let _reply = reply;
            panic!("a history job panics");
        });
        sessions.service.history(&project).send(job).unwrap();
        let refused = replied(&heard, 1).unwrap_err();
        assert_eq!(refused["message"]["id"], "went_wrong", "{refused}");
        sessions.send_to(2, 1, "ListVersions", json!({}));
        assert!(replied(&heard, 2).is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_panic_in_a_session_reaches_the_stream_as_a_log_before_the_replies_it_fails() {
        let (sessions, heard, _dir) = panicking().await;
        sessions.log_panics();
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 9, "OpenProject", open);
        replied(&heard, 0).unwrap();
        sessions.send_to(1, 9, "Compile", json!({}));
        let at = format!("thread 'texlocal-session-9' panicked at {}:", file!());
        let ours = |said: &Value| {
            said["value"]["text"]
                .as_str()
                .is_some_and(|t| t.starts_with(&at))
        };
        let wait = Duration::from_secs(10);
        let first = heard_within(&heard, wait, |said| ours(said) || said["type"] == "reply");
        let log = first.expect("the session panics");
        assert!(ours(&log), "a reply came before the log: {log}");
        assert_eq!(log["value"]["level"], "fault");
        let text = log["value"]["text"].as_str().unwrap();
        assert!(text.ends_with(":\nthe test compiler panics"), "{text}");
        assert_eq!(replied(&heard, 1).unwrap_err()["kind"], "internal");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_session_saves_what_it_can_and_says_so_of_each_document() {
        let (sessions, heard, dir) = panicking().await;
        let root = dir.path().join("P");
        fs::write(root.join("ch.tex"), "chapter\n").unwrap();
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        replied(&heard, 0).unwrap();
        let typed = |path| {
            sessions
                .document(1, path)
                .unwrap()
                .edit(0, 0, "% typed\n", None, false)
        };
        typed("main.tex");
        fs::set_permissions(root.join("main.tex"), fs::Permissions::from_mode(0o444)).unwrap();
        sessions.send_to(1, 1, "Open", json!({ "path": "ch.tex" }));
        assert_eq!(replied(&heard, 1).unwrap(), "ch.tex");
        typed("ch.tex");
        sessions.send_to(2, 1, "Clean", json!({}));
        let marked = |said: &Value| {
            let section = &said["value"]["event"]["value"];
            let ids = section["value"].as_array().into_iter().flatten();
            let ids: Vec<_> = ids.map(|doc| &doc["error"]["id"]).collect();
            section["type"] == "documents" && ids == ["stopped_saved", "stopped_unsaved"]
        };
        let wait = Duration::from_secs(10);
        heard_within(&heard, wait, marked).expect("each document marked");
        let lifecycle = |said: &Value| said["value"]["event"]["value"]["type"] == "lifecycle";
        let stopped = heard_within(&heard, wait, lifecycle).expect("the session stops");
        let unsaved = json!({ "type": "stopped", "value": { "unsaved": ["main.tex"] } });
        assert_eq!(stopped["value"]["event"]["value"]["value"], unsaved);
        let disk = |path| fs::read_to_string(root.join(path)).unwrap();
        assert_eq!(disk("ch.tex"), "% typed\nchapter\n");
        assert!(!disk("main.tex").starts_with("% typed"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn commands_after_a_close_are_refused_every_close_waits_and_closing_none_is_done() {
        let holds = Arc::new(Holds::default());
        let (sessions, heard, _dir) = compiling_with(Arc::clone(&holds) as _).await;
        let asked = [
            ("OpenProject", json!({ "id": "P", "autoCompile": false })),
            ("Compile", json!({})),
            ("CloseProject", json!({})),
            ("Compile", json!({})),
            ("Open", json!({ "path": "main.tex" })),
            ("CloseProject", json!({})),
        ];
        for (id, (command, args)) in (0..).zip(asked) {
            sessions.send_to(id, 1, command, args);
        }
        for id in [0, 1] {
            assert!(replied(&heard, id).is_ok());
        }
        for id in [3, 4] {
            assert_eq!(replied(&heard, id).unwrap_err()["kind"], "notFound");
        }
        assert!(sessions.document(1, "main.tex").is_none());
        holds.done.notify_one();
        for id in [2, 5] {
            assert_eq!(replied(&heard, id), Ok(json!(true)));
        }
        assert_eq!(holds.builds.load(Ordering::Relaxed), 1);
        sessions.send_to(6, 2, "CloseProject", json!({}));
        assert_eq!(replied(&heard, 6), Ok(json!(true)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_snapshot_before_an_edit_waits_on_the_history_and_not_the_session() {
        let (sessions, heard, _dir) = panicking().await;
        let open = json!({ "id": "P", "autoCompile": false });
        sessions.send_to(0, 1, "OpenProject", open);
        replied(&heard, 0).unwrap();
        sessions.send_to(1, 1, "SaveVersion", json!({ "name": "Draft" }));
        let draft = replied(&heard, 1).unwrap()["id"].take();
        let release = hold_history(&sessions);
        let replace =
            json!({ "query": "x", "replacement": "y", "matchCase": false, "wholeWord": false });
        sessions.send_to(2, 1, "Replace", replace);
        let restore = json!({ "id": draft, "paths": ["main.tex"] });
        sessions.send_to(3, 1, "RestoreVersion", restore);
        sessions.send_to(4, 1, "Save", json!({ "reporting": true }));
        assert_eq!(replied(&heard, 4), Ok(json!(true)));
        let early = heard_within(&heard, Duration::from_millis(300), |said| {
            said["type"] == "reply" && (said["value"]["id"] == 2 || said["value"]["id"] == 3)
        });
        assert_eq!(
            early, None,
            "a snapshot was taken while the history was held"
        );
        drop(release);
        for id in [2, 3] {
            assert!(replied(&heard, id).is_ok());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_close_applies_the_edits_sent_before_it_and_refuses_those_after() {
        let (sessions, heard, dir, release) = replacing_while_the_history_is_held().await;
        sessions.send_to(2, 1, "CloseProject", json!({}));
        sessions.send_to(3, 1, "Open", json!({ "path": "ch.tex" }));
        assert_eq!(replied(&heard, 3).unwrap_err()["kind"], "notFound");
        drop(release);
        assert!(replied(&heard, 1).unwrap()["snapshot"].is_string());
        assert_eq!(replied(&heard, 2), Ok(json!(true)));
        assert_eq!(chapter(&dir), "dog\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_version_asked_while_a_replace_waits_on_the_history_holds_its_writes() {
        let (sessions, heard, _dir, release) = replacing_while_the_history_is_held().await;
        sessions.send_to(2, 1, "SaveVersion", json!({ "name": "Draft" }));
        drop(release);
        assert!(replied(&heard, 1).is_ok());
        let changed = replied(&heard, 2).unwrap()["changed"].take();
        assert_eq!(changed, json!([{ "path": "ch.tex", "change": "changed" }]));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_waits_on_the_history_when_its_session_stops_is_answered_as_stopped() {
        let (sessions, heard, dir, release) = replacing_while_the_history_is_held().await;
        sessions.send_to(2, 1, "SaveVersion", json!({ "name": "Draft" }));
        sessions.send_to(3, 1, "SaveVersion", json!({ "name": "Final" }));
        sessions.send_to(4, 1, "Compile", json!({}));
        assert_eq!(replied(&heard, 4).unwrap_err()["kind"], "internal");
        drop(release);
        for id in [1, 2, 3] {
            let refused = replied(&heard, id).unwrap_err();
            assert_eq!(refused["message"]["id"], "session_stopped", "{refused}");
        }
        assert_eq!(chapter(&dir), "cat\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_close_or_a_failed_open_is_answered_only_once_its_project_is_free() {
        let (sessions, heard, dir) = panicking().await;
        let open = |id: &str| json!({ "id": id, "autoCompile": false });
        for (session, stops) in [(1, false), (2, true)] {
            let asked = session * 10;
            sessions.send_to(asked, session, "OpenProject", open("P"));
            assert!(replied(&heard, asked).unwrap().is_object());
            let registry = lock(&sessions.service.library);
            if stops {
                sessions.send_to(asked + 1, session, "Compile", json!({}));
            }
            sessions.send_to(asked + 2, session, "CloseProject", json!({}));
            let early = replied_within(&heard, asked + 2, Duration::from_millis(300));
            assert_eq!(
                early, None,
                "the close was answered before the project was free"
            );
            drop(registry);
            assert_eq!(replied(&heard, asked + 2).is_ok(), !stops);
        }
        let root = dir.path().join("P");
        let mode = |mode| fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
        mode(0);
        sessions.send_to(30, 3, "OpenProject", open("P"));
        let unreadable = replied(&heard, 30);
        mode(0o755);
        sessions.send_to(40, 4, "OpenProject", open("Q"));
        let unknown = replied(&heard, 40);
        for refused in [unreadable, unknown] {
            assert!(refused.is_err(), "{refused:?}");
        }
        assert!(lock(&sessions.service.library).is_empty());
        sessions.send_to(50, 5, "OpenProject", open("P"));
        assert!(replied(&heard, 50).unwrap().is_object());
    }
}
