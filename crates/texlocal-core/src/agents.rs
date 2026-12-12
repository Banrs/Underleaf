//! Which agents may use the app, and which are connected. This knows nothing of MCP: the server asks here before an
//! agent first works on a project, and the app draws what is published and answers what is asked.
//!
//! As in Xcode 27, the question is about one program and one project folder, and its answer can last: always, for a
//! day, or not at all. Lasting answers are kept in the app's settings.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};

use crate::events::{AgentOpen, Said};
use crate::service::{LibrarySection, Service};
use crate::settings::AppSettings;
use crate::{CoreError, lock, messages};

const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);

// Whether agents on this Mac may use the app: never, while it is open, or always, when an agent may also start it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AgentAccess {
    #[default]
    Never,
    WhileOpen,
    Always,
}

impl AgentAccess {
    pub(crate) fn is_never(&self) -> bool {
        *self == Self::Never
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AgentAnswer {
    AlwaysAllow,
    AllowForADay,
    DontAllow,
}

// A program let in to a project folder, for good or until a time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentGrant {
    pub program: String,
    pub folder: PathBuf,
    // Milliseconds since 1970; none for always.
    pub until: Option<u64>,
}

impl AgentGrant {
    fn covers(&self, program: &str, folder: &Path, now: u64) -> bool {
        self.program == program
            && folder.starts_with(&self.folder)
            && self.until.is_none_or(|until| now < until)
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct AgentsState {
    access: AgentAccess,
    // Each agent connected now, including any the app is asking about.
    connected: Vec<AgentInfo>,
    grants: Vec<AgentGrant>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentInfo {
    id: u64,
    // The program that started the agent's connection, such as claude or codex.
    program: String,
    // The project it last worked on, or is asking to, by name and session.
    project: Option<String>,
    session: Option<u64>,
    folder: Option<String>,
    // Whether the app is asking the user whether to let it work on that project.
    asking: bool,
    // What it is doing now, while a call it made is answered.
    activity: Option<AgentActivity>,
}

// What an agent's calls in flight are doing: building, or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AgentActivity {
    Compiling,
    Working,
}

pub(crate) struct Agents {
    access: watch::Sender<AgentAccess>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    next: u64,
    connected: BTreeMap<u64, Connection>,
    grants: Vec<AgentGrant>,
}

struct Connection {
    info: AgentInfo,
    question: Option<(PathBuf, oneshot::Sender<bool>)>,
    refused: HashSet<PathBuf>,
    calls: Vec<AgentActivity>,
}

impl Connection {
    fn finish(&mut self, allow: bool) {
        if let Some((_, answer)) = self.question.take() {
            self.info.asking = false;
            if !allow {
                self.info.project = None;
                self.info.session = None;
                self.info.folder = None;
            }
            let _ = answer.send(allow);
        }
    }
}

/// The time now, in milliseconds since 1970.
pub(crate) fn now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    since.as_millis() as u64
}

impl Agents {
    pub fn new(app: &AppSettings) -> Self {
        let held = Held {
            grants: app.agent_grants.clone(),
            ..Held::default()
        };
        Self {
            access: watch::Sender::new(app.agent_access),
            held: Mutex::new(held),
        }
    }

    pub fn access(&self) -> watch::Receiver<AgentAccess> {
        self.access.subscribe()
    }

    /// Answer only the question shown. A lasting answer also covers other connections of
    /// the same program waiting on that folder or one of its subfolders.
    fn answer(&self, id: u64, answer: AgentAnswer, dir: &Path) -> Result<(), CoreError> {
        let mut held = lock(&self.held);
        let Held {
            connected, grants, ..
        } = &mut *held;
        let agent = connected
            .values_mut()
            .find(|agent| agent.info.id == id && agent.question.is_some())
            .ok_or_else(|| CoreError::not_found(messages::no_such_agent()))?;
        let (folder, _) = agent.question.as_ref().expect("pending question");
        if answer == AgentAnswer::DontAllow {
            agent.refused.insert(folder.clone());
            agent.finish(false);
            return Ok(());
        }
        let now = now();
        let grant = AgentGrant {
            program: agent.info.program.clone(),
            folder: folder.clone(),
            until: (answer == AgentAnswer::AllowForADay).then_some(now + A_DAY.as_millis() as u64),
        };
        grants.retain(|kept| kept.until.is_none_or(|until| now < until));
        if let Err(err) = AppSettings::update(dir, |app| {
            app.agent_grants.clone_from(grants);
            app.agent_grants.push(grant.clone());
        }) {
            agent.finish(false);
            return Err(err);
        }
        for agent in connected.values_mut() {
            if let Some((folder, _)) = &agent.question
                && grant.covers(&agent.info.program, folder, now)
            {
                agent.finish(true);
            }
        }
        grants.push(grant);
        Ok(())
    }

    fn state(&self) -> AgentsState {
        let held = lock(&self.held);
        let now = now();
        let grants = held.grants.iter();
        AgentsState {
            access: *self.access.borrow(),
            connected: held
                .connected
                .values()
                .map(|agent| agent.info.clone())
                .collect(),
            grants: grants
                .filter(|grant| grant.until.is_none_or(|until| now < until))
                .cloned()
                .collect(),
        }
    }
}

/// An agent's connection, from when it connects until it is dropped.
pub struct Agent {
    service: Arc<Service>,
    id: u64,
    program: String,
    // Held while the connection is asked about a folder, so it is asked about one at a time and an answer is for the
    // folder shown.
    asking: tokio::sync::Mutex<()>,
}

impl Service {
    pub fn agent_access(&self) -> watch::Receiver<AgentAccess> {
        self.agents.access()
    }

    /// Asks the app to open a project of the library in its window, as the person would, for an agent. The app opens
    /// it without coming forward; the agent is asked about it at its first call about it, as for any project.
    pub fn open_for_agent(&self, id: &str) -> Result<(), CoreError> {
        self.project_to_open(id, &lock(&self.library))?;
        let no_app = || CoreError::conflict(messages::no_app());
        let hub = self.hub.get().ok_or_else(no_app)?;
        let open = AgentOpen { id: id.to_owned() };
        hub.send(Said::AgentOpen(open)).map_err(|_| no_app())
    }

    /// Counts an agent as connected, under the name of the program that started its connection.
    pub fn connect_agent(self: &Arc<Self>, program: &str) -> Agent {
        let program: String = (program.chars().filter(|c| !c.is_control()))
            .take(64)
            .collect();
        let program = match program.trim() {
            "" => "an agent",
            program => program,
        };
        let id = {
            let mut held = lock(&self.agents.held);
            held.next += 1;
            let id = held.next;
            let info = AgentInfo {
                id,
                program: program.to_owned(),
                project: None,
                session: None,
                folder: None,
                asking: false,
                activity: None,
            };
            held.connected.insert(
                id,
                Connection {
                    info,
                    question: None,
                    refused: HashSet::new(),
                    calls: Vec::new(),
                },
            );
            id
        };
        self.publish_agents();
        Agent {
            service: Arc::clone(self),
            id,
            program: program.to_owned(),
            asking: tokio::sync::Mutex::default(),
        }
    }

    pub(crate) fn answer_agent(&self, id: u64, answer: AgentAnswer) -> Result<(), CoreError> {
        let result = self.agents.answer(id, answer, &self.state_dir);
        self.publish_agents();
        result
    }

    pub(crate) fn forget_agent_grants(&self) -> Result<(), CoreError> {
        let mut held = lock(&self.agents.held);
        AppSettings::update(&self.state_dir, |app| app.agent_grants.clear())?;
        held.grants.clear();
        drop(held);
        self.publish_agents();
        Ok(())
    }

    pub(crate) fn set_agent_access(&self, access: AgentAccess) -> Result<(), CoreError> {
        let mut held = lock(&self.agents.held);
        AppSettings::update(&self.state_dir, |app| app.agent_access = access)?;
        self.agents.access.send_replace(access);
        if access == AgentAccess::Never {
            for agent in held.connected.values_mut() {
                agent.finish(false);
            }
        }
        drop(held);
        self.publish_agents();
        Ok(())
    }

    pub(crate) fn publish_agents(&self) {
        self.publish_section(LibrarySection::Agents(self.agents.state()));
    }
}

impl Agent {
    /// The name of the program that started the connection, such as claude.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Waits until the agent may work on a project, asking the user when no lasting answer covers its program and
    /// folder. A connection is asked about one folder at a time, and not again about a folder it was refused.
    pub async fn allowed(
        &self,
        session: u64,
        project: &str,
        folder: &Path,
    ) -> Result<(), CoreError> {
        let agents = &self.service.agents;
        let refusal = || Err(CoreError::denied(messages::agent_refused(project)));
        let _asking = self.asking.lock().await;
        let answer = {
            let mut held = lock(&agents.held);
            if *agents.access.borrow() == AgentAccess::Never
                || held.connected[&self.id].refused.contains(folder)
            {
                return refusal();
            }
            let now = now();
            let granted = held
                .grants
                .iter()
                .any(|grant| grant.covers(&self.program, folder, now));
            // The connection is long-lived. Every prompt needs its own id, so a stale
            // answer after cancellation cannot allow the next project on this connection.
            let Held {
                next, connected, ..
            } = &mut *held;
            let agent = connected.get_mut(&self.id).expect("connected");
            agent.info.project = Some(project.to_owned());
            agent.info.session = Some(session);
            agent.info.folder = Some(folder.to_string_lossy().into_owned());
            (!granted).then(|| {
                let (answer, asked) = oneshot::channel();
                *next += 1;
                agent.info.id = *next;
                agent.info.asking = true;
                agent.question = Some((folder.to_owned(), answer));
                asked
            })
        };
        self.service.publish_agents();
        if let Some(answer) = answer {
            let _question = Question(self);
            if !answer.await.unwrap_or(false) {
                return refusal();
            }
        }
        Ok(())
    }

    /// Counts a call as in flight until the guard is dropped, when it is answered or given up.
    pub fn calling(&self, activity: AgentActivity) -> Calling<'_> {
        self.calls(|calls| calls.push(activity));
        Calling {
            agent: self,
            activity,
        }
    }

    // Changes the calls in flight, and publishes what the agent is doing if that changed.
    fn calls(&self, change: impl FnOnce(&mut Vec<AgentActivity>)) {
        let changed = {
            let mut held = lock(&self.service.agents.held);
            let agent = held.connected.get_mut(&self.id).expect("connected");
            change(&mut agent.calls);
            let activity = agent
                .calls
                .iter()
                .copied()
                .min_by_key(|a| *a != AgentActivity::Compiling);
            std::mem::replace(&mut agent.info.activity, activity) != activity
        };
        if changed {
            self.service.publish_agents();
        }
    }
}

/// A call in flight; see [`Agent::calling`].
pub struct Calling<'a> {
    agent: &'a Agent,
    activity: AgentActivity,
}

impl Drop for Calling<'_> {
    fn drop(&mut self) {
        let activity = self.activity;
        self.agent.calls(|calls| {
            if let Some(at) = calls.iter().position(|a| *a == activity) {
                calls.swap_remove(at);
            }
        });
    }
}

/// A cancelled call withdraws its prompt, even when the connection stays open.
struct Question<'a>(&'a Agent);

impl Drop for Question<'_> {
    fn drop(&mut self) {
        let service = &self.0.service;
        let mut held = lock(&service.agents.held);
        let agent = held.connected.get_mut(&self.0.id).expect("connected");
        if agent.question.is_some() {
            agent.finish(false);
            drop(held);
            service.publish_agents();
        }
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        lock(&self.service.agents.held).connected.remove(&self.id);
        self.service.publish_agents();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_covers_its_program_inside_its_folder_until_it_ends() {
        let grant = |until| AgentGrant {
            program: "claude".into(),
            folder: "/p/thesis".into(),
            until,
        };
        let at = Path::new("/p/thesis");
        assert!(grant(None).covers("claude", at, 5));
        assert!(grant(None).covers("claude", Path::new("/p/thesis/ch"), 5));
        assert!(!grant(None).covers("claude", Path::new("/p/thesis2"), 5));
        assert!(!grant(None).covers("codex", at, 5));
        assert!(grant(Some(10)).covers("claude", at, 5));
        assert!(!grant(Some(10)).covers("claude", at, 10));
    }
}
