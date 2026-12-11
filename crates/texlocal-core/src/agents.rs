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
    connected: BTreeMap<u64, AgentInfo>,
    asking: BTreeMap<u64, Asking>,
    grants: Vec<AgentGrant>,
}

struct Asking {
    folder: PathBuf,
    answer: oneshot::Sender<bool>,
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

    pub fn set_access(&self, access: AgentAccess) {
        self.access.send_replace(access);
        if access == AgentAccess::Never {
            let mut held = lock(&self.held);
            for (id, asking) in std::mem::take(&mut held.asking) {
                if let Some(agent) = held.connected.get_mut(&id) {
                    agent.asking = false;
                }
                let _ = asking.answer.send(false);
            }
        }
    }

    /// Answers the question asked about an agent, and any other connection of the same program waiting on a folder
    /// the answer covers. Gives the grants to keep when the answer lasts.
    fn answer(&self, id: u64, answer: AgentAnswer) -> Result<Option<Vec<AgentGrant>>, CoreError> {
        let mut held = lock(&self.held);
        let gone = || CoreError::not_found(messages::no_such_agent());
        let asking = held.asking.remove(&id).ok_or_else(gone)?;
        let agent = held.connected.get_mut(&id).ok_or_else(gone)?;
        agent.asking = false;
        let program = agent.program.clone();
        let allow = answer != AgentAnswer::DontAllow;
        let _ = asking.answer.send(allow);
        if !allow {
            return Ok(None);
        }
        let until = (answer == AgentAnswer::AllowForADay).then(|| now() + A_DAY.as_millis() as u64);
        let grant = AgentGrant {
            program,
            folder: asking.folder,
            until,
        };
        let covered: Vec<u64> = (held.asking.iter())
            .filter(|(id, asking)| {
                held.connected
                    .get(id)
                    .is_some_and(|agent| agent.program == grant.program)
                    && asking.folder.starts_with(&grant.folder)
            })
            .map(|(id, _)| *id)
            .collect();
        for id in covered {
            if let Some(agent) = held.connected.get_mut(&id) {
                agent.asking = false;
            }
            if let Some(asking) = held.asking.remove(&id) {
                let _ = asking.answer.send(true);
            }
        }
        let now = now();
        held.grants.retain(|kept| {
            kept.until.is_none_or(|until| now < until)
                && !(kept.program == grant.program && kept.folder == grant.folder)
        });
        held.grants.push(grant);
        Ok(Some(held.grants.clone()))
    }

    fn state(&self) -> AgentsState {
        let held = lock(&self.held);
        let now = now();
        let grants = held.grants.iter();
        AgentsState {
            access: *self.access.borrow(),
            connected: held.connected.values().cloned().collect(),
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
    // The folders this connection was refused, so it isn't asked about one again.
    refused: Mutex<HashSet<PathBuf>>,
    // Held while the connection is asked about a folder, so it is asked about one at a time and an answer is for the
    // folder shown.
    asking: tokio::sync::Mutex<()>,
    // The calls in flight, each with what it does.
    calls: Mutex<Vec<AgentActivity>>,
}

impl Service {
    pub fn agent_access(&self) -> watch::Receiver<AgentAccess> {
        self.agents.access()
    }

    /// Asks the app to open a project of the library in its window, as the person would, for an agent. The app opens
    /// it without coming forward; the agent is asked about it at its first call about it, as for any project.
    pub fn open_for_agent(&self, id: &str) -> Result<(), CoreError> {
        self.project(id)?;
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
            held.connected.insert(id, info);
            id
        };
        self.publish_agents();
        Agent {
            service: Arc::clone(self),
            id,
            program: program.to_owned(),
            refused: Mutex::default(),
            asking: tokio::sync::Mutex::default(),
            calls: Mutex::default(),
        }
    }

    pub(crate) fn answer_agent(&self, id: u64, answer: AgentAnswer) -> Result<(), CoreError> {
        let kept = self.agents.answer(id, answer);
        self.publish_agents();
        if let Some(grants) = kept? {
            AppSettings::update(&self.state_dir, |app| app.agent_grants = grants)?;
        }
        Ok(())
    }

    pub(crate) fn forget_agent_grants(&self) -> Result<(), CoreError> {
        lock(&self.agents.held).grants.clear();
        self.publish_agents();
        AppSettings::update(&self.state_dir, |app| app.agent_grants.clear())
    }

    pub(crate) fn set_agent_access(&self, access: AgentAccess) -> Result<(), CoreError> {
        AppSettings::update(&self.state_dir, |app| app.agent_access = access)?;
        self.agents.set_access(access);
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
        if *agents.access.borrow() == AgentAccess::Never || lock(&self.refused).contains(folder) {
            return refusal();
        }
        let answer = {
            let mut held = lock(&agents.held);
            let now = now();
            let granted =
                (held.grants.iter()).any(|grant| grant.covers(&self.program, folder, now));
            let (answer, asked) = oneshot::channel();
            if !granted {
                let folder = folder.to_owned();
                held.asking.insert(self.id, Asking { folder, answer });
            }
            if let Some(agent) = held.connected.get_mut(&self.id) {
                agent.project = Some(project.to_owned());
                agent.session = Some(session);
                agent.folder = Some(folder.to_string_lossy().into_owned());
                agent.asking = !granted;
            }
            (!granted).then_some(asked)
        };
        self.service.publish_agents();
        let allowed = match answer {
            None => true,
            Some(asked) => asked.await.unwrap_or(false),
        };
        if allowed {
            return Ok(());
        }
        // A refusal holds for the connection; an allowance is a grant, looked up again each time, so forgetting it
        // or its day ending applies at once.
        lock(&self.refused).insert(folder.to_owned());
        // It isn't shown as working on the project it was refused.
        if let Some(agent) = lock(&agents.held).connected.get_mut(&self.id) {
            (agent.project, agent.session, agent.folder) = (None, None, None);
        }
        self.service.publish_agents();
        refusal()
    }
}

impl Agent {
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
            let mut calls = lock(&self.calls);
            change(&mut calls);
            let activity = (calls.iter().copied()).min_by_key(|a| *a != AgentActivity::Compiling);
            held.connected
                .get_mut(&self.id)
                .is_some_and(|agent| std::mem::replace(&mut agent.activity, activity) != activity)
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

impl Drop for Agent {
    fn drop(&mut self) {
        {
            let mut held = lock(&self.service.agents.held);
            held.connected.remove(&self.id);
            held.asking.remove(&self.id);
        }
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
