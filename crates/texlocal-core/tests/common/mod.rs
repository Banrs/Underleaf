#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::TempDir;
use texlocal_core::service::Service;
use texlocal_core::session::{LiveEvent, LiveRun, Preview, Project, RunEnd, Sessions, Sink};
use texlocal_core::{CoreError, ErrorKind};
use texlocal_latex::templates::ProjectTemplate;
use tokio::runtime::Handle;
use tokio::task::block_in_place;

#[derive(Debug, Deserialize)]
pub struct Refused {
    pub kind: ErrorKind,
    pub message: Value,
}

impl Refused {
    pub fn id(&self) -> &str {
        self.message["id"].as_str().unwrap()
    }

    pub fn text(&self) -> &str {
        self.message["text"].as_str().unwrap()
    }

    pub fn kind_and_id(&self) -> (ErrorKind, &str) {
        (self.kind, self.id())
    }
}

impl From<CoreError> for Refused {
    fn from(err: CoreError) -> Self {
        let (kind, message) = (err.kind, json!(err.message));
        Self { kind, message }
    }
}

/// Runs what the test waits on to its end. The test's thread blocks, as it does for each reply.
pub fn wait<T>(work: impl Future<Output = T>) -> T {
    block_in_place(|| Handle::current().block_on(work))
}

/// What requests can be sent to: the library, one of its sessions, the app's whole library or an agent's side of a
/// session.
pub trait Asks {
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused>;

    #[track_caller]
    fn call(&self, command: &str, args: Value) -> Value {
        let answer = self.ask(command, args);
        answer.unwrap_or_else(|err| panic!("{command}: {err:?}"))
    }

    #[track_caller]
    fn refusal(&self, command: &str, args: Value) -> Refused {
        self.ask(command, args).expect_err(command)
    }

    #[track_caller]
    fn refuses(&self, command: &str, args: Value, kind: ErrorKind) {
        let asked = format!("{command} {args}");
        let refused = self.ask(command, args).expect_err(&asked);
        assert_eq!(refused.kind, kind, "{asked}");
    }

    /// The latest first.
    #[track_caller]
    fn versions(&self) -> Vec<Value> {
        let versions = self.call("ListVersions", json!({}));
        versions.as_array().unwrap().clone()
    }

    #[track_caller]
    fn reasons(&self) -> Vec<Value> {
        let versions = self.versions().into_iter();
        versions
            .map(|mut version| version["reason"].take())
            .collect()
    }
}

pub struct Library {
    pub dir: TempDir,
    pub service: Arc<Service>,
}

impl Library {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (data, state) = (dir.path().join("data"), dir.path().join("state"));
        fs::create_dir(&data).unwrap();
        fs::create_dir(&state).unwrap();
        let helpers = std::env::var_os("TEXLOCAL_TEXPRESSO")
            .and_then(|program| Some(Path::new(&program).parent()?.to_path_buf()));
        let service = Arc::new(Service::new(data, state, helpers));
        Self { dir, service }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn create(&self, name: &str, template: &str) -> String {
        let made = json!({ "name": name, "template": template });
        let made = self.call("CreateProject", made);
        made["id"].as_str().unwrap().to_owned()
    }

    pub fn projects(&self) -> Value {
        json!(self.service.projects().unwrap())
    }

    pub fn project_root(&self, id: &str) -> PathBuf {
        self.service.project(id).unwrap().root
    }

    /// What the app's own settings file holds, or an empty object before there is one.
    pub fn app_settings(&self) -> Value {
        let file = self.path("state/.texlocal-app.json");
        file.exists().then(|| read_json(&file)).unwrap_or(json!({}))
    }

    pub fn set_app_settings(&self, settings: &Value) {
        let file = self.path("state/.texlocal-app.json");
        fs::write(file, settings.to_string()).unwrap();
    }
}

impl Asks for Library {
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused> {
        wait(self.service.call(command, args)).map_err(Refused::from)
    }
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

pub fn names(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item[key].as_str().unwrap().to_owned())
        .collect()
}

/// Every template by the name a request gives it, with its files.
pub fn templates() -> Vec<(String, &'static [(&'static str, &'static str)])> {
    let schema = json!(schemars::schema_for!(ProjectTemplate));
    let named = schema["oneOf"].as_array().unwrap().iter();
    let template = |one: &Value| {
        let template: ProjectTemplate = serde_json::from_value(one["const"].clone()).unwrap();
        (one["const"].as_str().unwrap().to_owned(), template.files())
    };
    named.map(template).collect()
}

pub fn write(root: &Path, files: &[(&str, &str)]) {
    for (rel, text) in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

pub fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes a script and lets it run. A child process writes it: one forked by another test while this one had the file
/// open for writing would keep it from being run.
pub fn program(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let written = Command::new("sh")
        .args(["-c", r#"printf %s "$1" > "$0" && chmod 755 "$0""#])
        .arg(path)
        .arg(script)
        .status();
    assert!(written.unwrap().success());
}

/// Writes a zip of `files`, each under the name it has in the zip.
pub fn write_zip<T: AsRef<[u8]>>(path: &Path, files: &[(&str, T)]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (entry, bytes) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*entry, options).unwrap();
        zip.write_all(bytes.as_ref()).unwrap();
    }
    zip.finish().unwrap();
}

/// Every entry of a zip with what it holds, by name.
pub fn read_zip(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
    let mut entries = BTreeMap::new();
    for at in 0..zip.len() {
        let mut entry = zip.by_index(at).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(entry.name().unwrap().into_owned(), bytes);
    }
    entries
}

/// The lines a comparison's rows change, in order: "-" before one taken out and "+" before one put in.
pub fn changed_lines(rows: &Value) -> Vec<String> {
    let rows = rows.as_array().unwrap().iter();
    let changed = rows.filter(|row| row["type"] != "same").map(|row| {
        let sign = if row["type"] == "added" { "+" } else { "-" };
        format!("{sign}{}", row["value"].as_str().unwrap())
    });
    changed.collect()
}

pub struct Trashed(pub PathBuf);

impl Drop for Trashed {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0).or_else(|_| fs::remove_file(&self.0));
    }
}

/// What a library's sessions are given to tell the app through, and what they said.
pub fn listener() -> (Box<dyn Fn(String) + Send + Sync>, Receiver<Value>) {
    let (tx, said) = channel();
    let listener = move |event: String| {
        let _ = tx.send(serde_json::from_str(&event).unwrap());
    };
    (Box::new(listener), said)
}

pub const PATIENCE: Duration = Duration::from_secs(120);

#[track_caller]
pub fn wait_until(why: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "{why}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub struct Rig {
    pub library: Library,
    pub sessions: Arc<Sessions>,
    pub id: String,
    pub tex: Value,
    events: Receiver<Value>,
    seen: Mutex<Vec<Value>>,
    asked: AtomicU64,
    sent: Mutex<HashMap<u64, (u64, String)>>,
    open: Mutex<BTreeSet<u64>>,
}

pub const SESSION: u64 = 1;

impl Rig {
    pub fn open(files: &[(&str, &str)]) -> Self {
        Self::open_with(files, |_| {})
    }

    pub fn open_with(files: &[(&str, &str)], prepare: impl FnOnce(&Library)) -> Self {
        Self::start(files, prepare, None)
    }

    pub fn previewing(
        files: &[(&str, &str)],
        prepare: impl FnOnce(&Library),
    ) -> (Self, Arc<FakePreview>) {
        let preview = Arc::new(FakePreview::default());
        let rig = Self::start(files, prepare, Some(Arc::clone(&preview)));
        (rig, preview)
    }

    fn start(
        files: &[(&str, &str)],
        prepare: impl FnOnce(&Library),
        preview: Option<Arc<FakePreview>>,
    ) -> Self {
        let library = Library::new();
        let id = library.create("P", "blank");
        let root = library.project_root(&id);
        fs::remove_file(root.join("main.tex")).unwrap();
        write(&root, files);
        prepare(&library);
        let (listener, events) = listener();
        let service = Arc::clone(&library.service);
        let sessions = Arc::new(match preview {
            Some(preview) => {
                let compiler = Arc::new(Arc::clone(&service));
                let preview = Arc::new(Previewing(preview));
                Sessions::with_compiler(service, compiler, preview, true, listener)
            }
            None => Sessions::new(service, listener),
        });
        let mut rig = Self {
            library,
            sessions,
            id,
            tex: Value::Null,
            events,
            seen: Mutex::default(),
            asked: AtomicU64::default(),
            sent: Mutex::default(),
            open: Mutex::default(),
        };
        let tex = |e: &Value| e["type"] == "library" && e["value"]["type"] == "tex";
        rig.tex = rig.find(tex)["value"]["value"].take();
        rig.forget();
        rig.open_in(SESSION, &rig.id);
        rig
    }

    pub fn root(&self) -> PathBuf {
        self.library.project_root(&self.id)
    }

    #[track_caller]
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.root().join(rel)).unwrap()
    }

    pub fn session(&self, id: u64) -> Session<'_> {
        Session(self, id)
    }

    /// The whole library as the app asks it, whose events and replies come to the rig.
    pub fn app(&self) -> App<'_> {
        App(self)
    }

    pub fn agent(&self) -> Agent<'_> {
        Agent(self)
    }

    #[track_caller]
    pub fn open_in(&self, session: u64, project: impl Serialize) -> Value {
        let open = json!({ "id": project, "autoCompile": false });
        self.session(session).call("OpenProject", open)
    }

    /// Adds a folder to the library in place. The project it is there.
    #[track_caller]
    pub fn add_folder(&self, folder: &Path) -> Value {
        self.app().call("OpenPath", json!({ "path": folder }))["project"].take()
    }

    #[track_caller]
    pub fn set(&self, patch: Value) {
        self.call("SetSettings", json!({ "patch": patch }));
    }

    /// Builds the project and waits for the build to end.
    #[track_caller]
    pub fn build(&self) -> Value {
        self.call("Compile", json!({}));
        self.event("buildFinished", |_| true);
        self.section("build", |b| !b["result"].is_null())
    }

    pub fn send_library(&self, command: &str, args: Value) -> u64 {
        let id = self.asked.fetch_add(1, Ordering::Relaxed);
        self.sessions.send(id, command, args);
        id
    }

    #[track_caller]
    pub fn listed(&self, matching: impl Fn(&Value) -> bool) -> Value {
        let listed = |e: &Value| {
            e["type"] == "library"
                && e["value"]["type"] == "projects"
                && matching(&e["value"]["value"])
        };
        self.find(listed)["value"]["value"].take()
    }

    pub fn send(&self, session: u64, command: &str, args: Value) -> u64 {
        let id = self.asked.fetch_add(1, Ordering::Relaxed);
        self.sent
            .lock()
            .unwrap()
            .insert(id, (session, command.to_owned()));
        self.sessions.send_to(id, session, command, args);
        id
    }

    #[track_caller]
    pub fn reply(&self, id: u64) -> Result<Value, Refused> {
        let mut reply = self.find(|e| e["type"] == "reply" && e["value"]["id"] == id);
        let mut answer = reply["value"]["answer"].take();
        let ok = (answer["type"] == "ok").then(|| answer["value"].take());
        if let (Some(ok), Some((session, command))) = (&ok, self.sent.lock().unwrap().remove(&id)) {
            let mut open = self.open.lock().unwrap();
            match command.as_str() {
                "OpenProject" => open.insert(session),
                "CloseProject" if *ok == true => open.remove(&session),
                _ => false,
            };
        }
        ok.ok_or_else(|| serde_json::from_value(answer["value"].take()).unwrap())
    }

    pub fn open_document(&self, path: &str) -> texlocal_core::session::Document {
        assert_eq!(self.call("Open", json!({ "path": path })), path);
        self.sessions.document(SESSION, path).unwrap()
    }

    #[track_caller]
    pub fn event(&self, kind: &str, matching: impl Fn(&Value) -> bool) -> Value {
        self.event_matching(None, kind, matching)
    }

    #[track_caller]
    pub fn section(&self, kind: &str, matching: impl Fn(&Value) -> bool) -> Value {
        self.section_matching(None, kind, matching)
    }

    #[track_caller]
    pub fn event_in(&self, session: u64, kind: &str, matching: impl Fn(&Value) -> bool) -> Value {
        self.event_matching(Some(session), kind, matching)
    }

    #[track_caller]
    pub fn section_in(&self, session: u64, kind: &str, matching: impl Fn(&Value) -> bool) -> Value {
        self.section_matching(Some(session), kind, matching)
    }

    #[track_caller]
    fn event_matching(
        &self,
        session: Option<u64>,
        kind: &str,
        matching: impl Fn(&Value) -> bool,
    ) -> Value {
        let event = |e: &Value| {
            let event = &e["value"]["event"];
            e["type"] == "event"
                && session.is_none_or(|session| e["value"]["session"] == session)
                && event["type"] == kind
                && matching(&event["value"])
        };
        self.find(event)["value"]["event"]["value"].take()
    }

    #[track_caller]
    fn section_matching(
        &self,
        session: Option<u64>,
        kind: &str,
        matching: impl Fn(&Value) -> bool,
    ) -> Value {
        let section = |s: &Value| s["type"] == kind && matching(&s["value"]);
        self.event_matching(session, "section", section)["value"].take()
    }

    #[track_caller]
    pub fn find(&self, matching: impl Fn(&Value) -> bool) -> Value {
        if let Some(found) = self.seen.lock().unwrap().iter().find(|e| matching(e)) {
            return found.clone();
        }
        let deadline = Instant::now() + PATIENCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = self.events.recv_timeout(left) else {
                panic!("no matching event came");
            };
            self.seen.lock().unwrap().push(event.clone());
            if matching(&event) {
                return event;
            }
        }
    }

    pub fn heard(&self, kind: &str) -> bool {
        self.said().contains(&kind.to_owned())
    }

    pub fn said(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        let kind = |e: &Value| {
            let event = &e["value"]["event"];
            let kind = if e["type"] != "event" {
                &e["type"]
            } else if event["type"] == "section" {
                &event["value"]["type"]
            } else {
                &event["type"]
            };
            kind.as_str().unwrap().to_owned()
        };
        seen.iter().map(kind).collect()
    }

    pub fn listen(&self, quiet: Duration) {
        while let Ok(event) = self.events.recv_timeout(quiet) {
            self.seen.lock().unwrap().push(event);
        }
    }

    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
        while self.events.try_recv().is_ok() {}
    }
}

pub struct Session<'a>(&'a Rig, u64);
pub struct App<'a>(&'a Rig);
pub struct Agent<'a>(&'a Rig);

impl Asks for Rig {
    #[track_caller]
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused> {
        self.session(SESSION).ask(command, args)
    }
}

impl Asks for Session<'_> {
    #[track_caller]
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused> {
        self.0.reply(self.0.send(self.1, command, args))
    }
}

impl Asks for App<'_> {
    #[track_caller]
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused> {
        self.0.reply(self.0.send_library(command, args))
    }
}

impl Asks for Agent<'_> {
    fn ask(&self, command: &str, args: Value) -> Result<Value, Refused> {
        wait(self.0.sessions.ask(SESSION, command, args)).map_err(Refused::from)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let opening: Vec<u64> = (self.sent.lock().unwrap().iter())
            .filter(|(_, (_, command))| command == "OpenProject")
            .map(|(id, _)| *id)
            .collect();
        for id in opening {
            let _ = self.reply(id);
        }
        let open = std::mem::take(&mut *self.open.lock().unwrap());
        for session in open {
            let closed = self.reply(self.send(session, "CloseProject", json!({})));
            assert!(
                matches!(closed, Ok(Value::Bool(true))),
                "session {session} closes at the end of the test: {closed:?}"
            );
        }
        wait_until("the session threads end", || {
            Arc::strong_count(&self.sessions) == 1
        });
    }
}

#[derive(Default)]
pub struct FakePreview {
    sink: Mutex<Option<Sink>>,
    pub log: Mutex<String>,
    revision: AtomicU64,
    pub caret: Mutex<Option<usize>>,
    texts: Mutex<HashMap<String, String>>,
}

impl FakePreview {
    pub fn text(&self, path: &str) -> Option<String> {
        self.texts.lock().unwrap().get(path).cloned()
    }

    pub fn running(&self) -> bool {
        self.sink.lock().unwrap().is_some()
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    pub fn send(&self, event: LiveEvent) {
        if let Some(sink) = &*self.sink.lock().unwrap() {
            sink(event);
        }
    }

    pub fn typeset(&self, pdf: &Path, pages: u32, revision: u64) {
        self.send(LiveEvent::Document {
            path: pdf.to_string_lossy().into_owned(),
            pages,
            run: RunEnd::Complete,
            changed: Vec::new(),
            revision,
        });
    }
}

struct Previewing(Arc<FakePreview>);

impl Preview for Previewing {
    fn available(&self, _: &str) -> bool {
        true
    }

    fn start(
        &self,
        _: &Project,
        _: &str,
        _: &str,
        sink: Sink,
    ) -> Result<Arc<dyn LiveRun>, CoreError> {
        *self.0.sink.lock().unwrap() = Some(sink);
        self.0.revision.store(0, Ordering::Relaxed);
        self.0.texts.lock().unwrap().clear();
        Ok(self.0.clone())
    }
}

impl LiveRun for FakePreview {
    fn open(&self, path: &str, text: &str) {
        (self.texts.lock().unwrap()).insert(path.to_owned(), text.to_owned());
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    fn change(&self, path: &str, offset: usize, remove: usize, text: &str) {
        let mut texts = self.texts.lock().unwrap();
        let file = texts
            .get_mut(path)
            .expect("a change follows its file's open");
        file.replace_range(offset..offset + remove, text);
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    fn view(&self, _: u32, _: u32) {}

    fn caret(&self, _: &str, offset: usize) {
        *self.caret.lock().unwrap() = Some(offset);
    }

    fn rescan(&self) {}

    fn mark(&self, _: u64) {}

    fn log(&self) -> String {
        String::new()
    }

    fn tex_log(&self) -> Option<String> {
        Some(self.log.lock().unwrap().clone())
    }

    fn stop(&self) {
        self.sink.lock().unwrap().take();
    }
}

/// A server on a free port of the loopback. It answers each request, head and body, as `answer` says and keeps each.
pub struct Served {
    pub port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Served {
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

pub fn serve(answer: impl Fn(&str) -> (u16, String) + Send + 'static) -> Served {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let requests = Arc::clone(&asked);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            let mut read = [0; 4096];
            let complete = |request: &str| {
                request.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = head.to_ascii_lowercase().lines().find_map(|line| {
                        Some(
                            line.strip_prefix("content-length:")?
                                .trim()
                                .parse()
                                .unwrap(),
                        )
                    });
                    body.len() >= length.unwrap_or(0)
                })
            };
            while !complete(&request) {
                let n = stream.read(&mut read).unwrap();
                assert!(n > 0, "{request}");
                request.push_str(std::str::from_utf8(&read[..n]).unwrap());
            }
            let (status, body) = answer(&request);
            requests.lock().unwrap().push(request);
            let head = format!(
                "HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all((head + &body).as_bytes()).unwrap();
        }
    });
    Served { port, asked }
}

/// A port of the loopback that nothing listens on.
pub fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Applies an edit the core answered to the document, as the editor would. Whether the document took it.
pub fn apply(doc: &texlocal_core::session::Document, edit: &Value) -> bool {
    let at = |key: &str| edit[key].as_u64().unwrap() as u32;
    let text = edit["text"].as_str().unwrap();
    doc.edit(at("start"), at("length"), text, None, false)
        .is_some()
}

/// Whether Pandoc 3.1.6 or later is installed for the tests that run it; they pass without it.
pub fn pandoc() -> bool {
    let said = Command::new("pandoc").arg("--version").output();
    let said = said.map(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let found = said.is_ok_and(|said| {
        let version = said.split_whitespace().nth(1).unwrap_or_default();
        let parts = version.split('.').map_while(|part| part.parse().ok());
        parts.collect::<Vec<u32>>() >= vec![3, 1, 6]
    });
    if !found {
        eprintln!("Pandoc 3.1.6 or later isn't installed, so this test checks nothing.");
    }
    found
}
