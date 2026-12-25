use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak, mpsc};

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use texlocal_latex::message::Message;
use texlocal_latex::templates::ProjectTemplate;
use tokio::sync::oneshot;

use crate::agents::{AgentAccess, AgentAnswer, Agents, AgentsState};
use crate::convert::{self, ImportedDocument};
use crate::events::{Log, LogLevel, Said, Sent};
use crate::messages;
use crate::pandoc::{self, PandocStatus};
use crate::paths::Project;
use crate::process::{Processes, Tools};
use crate::projects::{self, History, Job, Opening, ProjectInfo, RestorationProject};
use crate::protocol::requests;
use crate::settings::{AppSettings, Engine};
use crate::tex::{self, TexStatus};
use crate::texpresso;
use crate::update::{self, UpdateCheck, UpdatesState};
use crate::{CoreError, git, import, lock, tinytex};

pub struct Service {
    pub(crate) data_dir: PathBuf,
    pub(crate) state_dir: PathBuf,
    helpers: Option<PathBuf>,
    pub(crate) processes: Arc<Processes>,
    pub(crate) texpresso: Arc<texpresso::Manager>,
    pub(crate) library: Mutex<Vec<(String, PathBuf)>>,
    pub(crate) tex_found: tokio::sync::watch::Sender<bool>,
    tex_queue: Mutex<Option<oneshot::Receiver<()>>>,
    histories: Mutex<HashMap<PathBuf, Weak<mpsc::Sender<Job>>>>,
    pub(crate) hub: OnceLock<mpsc::Sender<Said>>,
    sent: Mutex<Sent<LibrarySection>>,
    pub(crate) agents: Agents,
    zotero_port: AtomicU16,
    git_config: OnceLock<PathBuf>,
    // Held while TeXLocal asks for its latest release, so each check sees when the one before it asked.
    pub(crate) update_check: tokio::sync::Mutex<()>,
    // The port of the loopback where a test's server stands in for GitHub's API, or 0 for GitHub.
    update_stand_in: AtomicU16,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub(crate) enum LibrarySection {
    Projects(Vec<ProjectInfo>),
    Tex(TexStatus),
    Agents(AgentsState),
    Updates(UpdatesState),
}

pub(crate) struct InSession {
    service: Arc<Service>,
    id: String,
}

impl Drop for InSession {
    fn drop(&mut self) {
        let mut open = lock(&self.service.library);
        if let Some(at) = open.iter().position(|(id, _)| *id == self.id) {
            open.swap_remove(at);
        }
    }
}

requests! {
    Library(async service: Service) {
        CheckTex {} -> TexStatus = Ok(service.status().await),
        SetTexpressoDir { dir: Option<PathBuf> } -> TexStatus
            = service.set_bin_dir(dir, "texpresso", messages::no_texpresso_there, |app, bin| app.texpresso_dir = bin).await,
        SetTexDir { dir: Option<PathBuf> } -> TexStatus
            = service.set_bin_dir(dir, "latexmk", messages::no_latexmk, |app, bin| app.tex_dir = bin).await,
        InstallTex {} -> TexStatus = {
            let installed = tinytex::install(&service.tools(None)).await;
            let _turn = service.tex_turn().await;
            let status = service.status().await;
            installed.map(|()| status)
        },
        CheckPandoc {} -> Option<PandocStatus> = Ok(pandoc::found(service).await.ok()),
        InstallPandoc {} -> PandocStatus = pandoc::install(service).await,
        ReloadProjects {} -> () = service.publish_projects(),
        FindRestorationProject { id: String } -> Option<RestorationProject>
            = projects::restoration_project(service, &id),
        CreateProject { name: String, template: ProjectTemplate, engine: Option<Engine> } -> ProjectInfo
            = service.relisted(projects::create_project(service, &name, template, engine)),
        ImportDocument { path: PathBuf } -> ImportedDocument
            = service.relisted(convert::import(service, &path).await),
        CloneProject { url: String, name: Option<String> } -> ProjectInfo
            = service.relisted(git::clone(service, &url, name).await),
        DuplicateProject { id: String, name: String } -> ProjectInfo
            = service.relisted(import::duplicate_project(service, &id, &name)),
        FreeProjectName {} -> String = projects::free_project_name(&service.data_dir),
        RenameProject { id: String, name: String } -> ProjectInfo = service.relisted(
            service
                .unless_open(&id, messages::close_before_renaming)
                .and_then(|_library| projects::rename_project(service, &id, &name)),
        ),
        TrashProject { id: String } -> PathBuf = service.relisted(
            service
                .unless_open(&id, messages::close_before_trashing)
                .and_then(|_library| projects::trash_project(service, &id)),
        ),
        PutBackProject { id: String, trashed: PathBuf } -> ()
            = service.relisted(projects::put_back_project(service, &id, &trashed)),
        KillAll {} -> () = Ok(service.kill_all()),
        OpenPath { path: PathBuf, defer_relist: Option<bool> } -> Opening = {
            let opening = projects::open_path(service, &path);
            if defer_relist == Some(true) { opening } else { service.relisted(opening) }
        },
        ForgetFolder { id: String } -> () = service.relisted(projects::forget_folder(service, &id)),
        SetAgentAccess { access: AgentAccess } -> () = service.set_agent_access(access),
        AnswerAgent { id: u64, answer: AgentAnswer } -> () = service.answer_agent(id, answer),
        ForgetAgentGrants {} -> () = service.forget_agent_grants(),
        SetUpdateChecks { on: bool } -> () = service.set_update_checks(on),
        CheckForUpdate {} -> UpdateCheck = update::check(service).await,
        CheckForUpdateByItself {} -> Option<UpdateCheck> = update::check_by_itself(service).await,
    }
}

impl Service {
    pub fn new(data_dir: PathBuf, state_dir: PathBuf, helpers: Option<PathBuf>) -> Self {
        let processes = Arc::new(Processes::default());
        let cache = state_dir.join(".texpresso");
        let agents = Agents::new(&AppSettings::read(&state_dir));
        Self {
            data_dir,
            state_dir,
            helpers,
            texpresso: Arc::new(texpresso::Manager::new(Arc::clone(&processes), cache)),
            processes,
            library: Mutex::default(),
            tex_found: tokio::sync::watch::Sender::new(false),
            tex_queue: Mutex::default(),
            histories: Mutex::default(),
            hub: OnceLock::new(),
            sent: Mutex::default(),
            agents,
            zotero_port: AtomicU16::new(23119),
            git_config: OnceLock::new(),
            update_check: tokio::sync::Mutex::default(),
            update_stand_in: AtomicU16::new(0),
        }
    }

    /// Asks Zotero at another port of the loopback, where a test's server stands in for it.
    pub fn ask_zotero_at(&self, port: u16) {
        self.zotero_port.store(port, Ordering::Relaxed);
    }

    /// Runs git with `file` as the person's own config and without the system's, where a test's stands in for them.
    pub fn use_git_config(&self, file: PathBuf) {
        let _ = self.git_config.set(file);
    }

    /// Asks a server at a port of the loopback for TeXLocal's latest release, where a test's stands in for GitHub's
    /// API.
    pub fn ask_for_updates_at(&self, port: u16) {
        self.update_stand_in.store(port, Ordering::Relaxed);
    }

    pub(crate) fn update_stand_in(&self) -> Option<u16> {
        Some(self.update_stand_in.load(Ordering::Relaxed)).filter(|port| *port != 0)
    }

    pub(crate) fn git_config(&self) -> Option<PathBuf> {
        self.git_config.get().cloned()
    }

    pub(crate) fn zotero(&self) -> String {
        let port = self.zotero_port.load(Ordering::Relaxed);
        format!("http://127.0.0.1:{port}")
    }

    pub fn projects(&self) -> Result<Vec<ProjectInfo>, CoreError> {
        projects::list_projects(self)
    }

    fn publish_projects(&self) -> Result<(), CoreError> {
        if self.hub.get().is_some() {
            let mut sent = lock(&self.sent);
            self.publish(&mut sent, LibrarySection::Projects(self.projects()?));
        }
        Ok(())
    }

    pub(crate) fn publish_section(&self, section: LibrarySection) {
        self.publish(&mut lock(&self.sent), section);
    }

    fn publish(&self, sent: &mut Sent<LibrarySection>, section: LibrarySection) {
        if let Some(hub) = self.hub.get()
            && let Some(said) = sent.changed(&section)
        {
            let _ = hub.send(Said::Library(said));
        }
    }

    pub(crate) fn relist(&self) {
        if let (Err(err), Some(hub)) = (self.publish_projects(), self.hub.get()) {
            let text = format!("The projects couldn’t be listed: {err}");
            let _ = hub.send(Said::Log(Log {
                level: LogLevel::Error,
                text,
            }));
        }
    }

    fn relisted<T>(&self, done: Result<T, CoreError>) -> Result<T, CoreError> {
        self.relist();
        done
    }

    /// Also used before asking the app to open a window for an agent. The session checks
    /// again under the same lock as registration in case another project opened meanwhile.
    pub(crate) fn project_to_open(
        &self,
        id: &str,
        library: &[(String, PathBuf)],
    ) -> Result<Project, CoreError> {
        let project = self.project(id)?;
        let root = &project.root;
        if let Some((open, at)) = library
            .iter()
            .find(|(open, at)| open == id || at.starts_with(root) || root.starts_with(at))
        {
            return Err(CoreError::conflict(if open == id {
                messages::project_open()
            } else {
                messages::shares_folder(at.file_name().unwrap_or_default().display())
            }));
        }
        Ok(project)
    }

    pub(crate) fn in_session(
        self: &Arc<Self>,
        id: &str,
    ) -> Result<(Project, InSession), CoreError> {
        let mut library = lock(&self.library);
        let project = self.project_to_open(id, &library)?;
        library.push((id.to_owned(), project.root.clone()));
        let in_session = InSession {
            service: Arc::clone(self),
            id: id.to_owned(),
        };
        Ok((project, in_session))
    }

    pub(crate) fn unless_open(
        &self,
        id: &str,
        refused: fn() -> Message,
    ) -> Result<MutexGuard<'_, Vec<(String, PathBuf)>>, CoreError> {
        let library = lock(&self.library);
        if library.iter().any(|(open, _)| open == id) {
            return Err(CoreError::conflict(refused()));
        }
        Ok(library)
    }

    pub(crate) fn history(&self, project: &Project) -> Arc<mpsc::Sender<Job>> {
        let mut histories = lock(&self.histories);
        histories.retain(|_, history| history.strong_count() > 0);
        if let Some(history) = histories.get(&project.history).and_then(Weak::upgrade) {
            return history;
        }
        let history = Arc::new(History::queue(project));
        histories.insert(project.history.clone(), Arc::downgrade(&history));
        history
    }

    fn kill_all(&self) {
        self.processes.kill_all();
        self.texpresso.stop_all();
    }

    pub fn project(&self, id: &str) -> Result<Project, CoreError> {
        Project::find(self, id)
    }

    fn tex_turn(&self) -> impl Future<Output = oneshot::Sender<()>> + use<> {
        let (turn, next) = oneshot::channel();
        let before = lock(&self.tex_queue).replace(next);
        async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            turn
        }
    }

    async fn status(&self) -> TexStatus {
        let app = AppSettings::read(&self.state_dir);
        let shown = |dir: Option<PathBuf>| dir.map(|d| d.to_string_lossy().into_owned());
        let mut found = tex::tex_available(&self.tools(None)).await;
        found.texpresso = shown(texpresso::discover(&self.tool_paths().1));
        found.tex_dir = shown(app.tex_dir);
        found.texpresso_dir = shown(app.texpresso_dir);
        self.tex_found.send_replace(found.available);
        self.publish(&mut lock(&self.sent), LibrarySection::Tex(found.clone()));
        found
    }

    async fn set_bin_dir(
        &self,
        dir: Option<PathBuf>,
        program: &str,
        missing: fn() -> Message,
        set: fn(&mut AppSettings, Option<PathBuf>),
    ) -> Result<TexStatus, CoreError> {
        let missing = || CoreError::bad_request(missing());
        let bin = dir.map(|dir| tex::bin_dir(&dir, program).ok_or_else(missing));
        let bin = bin.transpose()?;
        AppSettings::update(&self.state_dir, |app| set(app, bin))?;
        Ok(self.status().await)
    }

    /// What runs a tool with the PATH compiles run with, ending with the session `owner` if one is given.
    pub(crate) fn tools(&self, owner: Option<u64>) -> Tools {
        Tools {
            processes: Arc::clone(&self.processes),
            owner,
            path: self.tool_paths().0,
        }
    }

    pub(crate) fn tool_paths(&self) -> (String, String) {
        tex::tool_paths(&AppSettings::read(&self.state_dir), self.helpers.as_ref())
    }

    pub fn call(
        self: &Arc<Self>,
        name: &str,
        args: Value,
    ) -> impl Future<Output = Result<Value, CoreError>> + Send + use<> {
        let request = Library::parse(name, args);
        let tex = matches!(
            request,
            Ok(Library::CheckTex(..) | Library::SetTexpressoDir(..) | Library::SetTexDir(..))
        );
        let turn = tex.then(|| self.tex_turn());
        let service = Arc::clone(self);
        async move {
            let _turn = match turn {
                Some(turn) => Some(turn.await),
                None => None,
            };
            request?.run(&service).await
        }
    }
}
