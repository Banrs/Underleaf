//! Git for an open project. Each request runs git off the actor once the open documents are saved; one that changes
//! files saves a version first, then has the documents and the tree take what changed as they take a change on disk.

use std::future::Future;

use serde::Serialize;

use super::actor::Actor;
use super::watch::Change;
use super::{Msg, Pending};
use crate::git::{Git, GitState};
use crate::paths::RelPath;
use crate::projects::{History, Reason, Taken};
use crate::{CoreError, messages};

impl Actor {
    /// Saves the open documents, then answers with what `run` makes of the project's git.
    pub fn git<T, F>(&mut self, run: impl FnOnce(Git) -> F, reply: Pending<T>)
    where
        T: Serialize + 'static,
        F: Future<Output = Result<T, CoreError>> + Send + 'static,
    {
        let saved = self.docs.save_first(&mut self.core);
        match saved.and_then(|()| self.git_here()) {
            Ok(git) => {
                let running = run(git);
                tokio::spawn(async move { reply.send(running.await) });
            }
            Err(err) => reply.send(Err(err)),
        }
    }

    /// As `git`, on files an agent may name only where it may change them.
    pub fn git_on<T, F>(
        &mut self,
        paths: Vec<RelPath>,
        agent: bool,
        run: impl FnOnce(Git, Vec<RelPath>) -> F,
        reply: Pending<T>,
    ) where
        T: Serialize + 'static,
        F: Future<Output = Result<T, CoreError>> + Send + 'static,
    {
        match self.git_reaches(&paths, agent) {
            Ok(()) => self.git(|git| run(git, paths), reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    pub fn git_discard(&mut self, paths: Vec<RelPath>, agent: bool, reply: Pending<GitState>) {
        match self.git_reaches(&paths, agent) {
            Ok(()) => self.git_changing(
                Reason::Discard,
                move |git| async move { git.discard(&paths).await },
                reply,
            ),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Refuses an agent a file out of its reach, and a folder, which can hold one.
    fn git_reaches(&self, paths: &[RelPath], agent: bool) -> Result<(), CoreError> {
        for path in paths.iter().filter(|_| agent) {
            if self.agent_path(&path.0)?.is_dir() {
                let refused = messages::git_names_files(&path.0);
                return Err(CoreError::bad_request(refused));
            }
        }
        Ok(())
    }

    /// As `git`, saving a version for `reason` before `run` changes files.
    pub fn git_changing<F>(
        &mut self,
        reason: Reason,
        run: impl FnOnce(Git) -> F + Send + 'static,
        reply: Pending<GitState>,
    ) where
        F: Future<Output = Result<GitState, CoreError>> + Send + 'static,
    {
        let git = match self.text_to_edit().and_then(|_| self.git_here()) {
            Ok(git) => git,
            Err(err) => return reply.send(Err(err)),
        };
        let (project, tx) = (self.core.project.clone(), self.core.tx.clone());
        let runtime = tokio::runtime::Handle::current();
        let take = move |history: &History| history.take(&project, Taken::Before(reason));
        self.core.off_thread(take, move |taken| {
            runtime.spawn(async move {
                let done = match taken.unwrap_or_else(|| Err(super::gone())) {
                    Ok(_) => run(git).await,
                    Err(err) => Err(err),
                };
                let changed = move |actor: &mut Self| {
                    let path = actor.core.project.root.clone();
                    let root = Change {
                        path,
                        structural: true,
                    };
                    actor.tree.changed(&mut actor.core, vec![root]);
                    reply.send(done);
                };
                let _ = tx.send(Msg::Snapshotted(Box::new(changed)));
            });
        });
    }

    fn git_here(&self) -> Result<Git, CoreError> {
        Git::new(
            &self.core.service,
            Some(self.core.children),
            &self.core.project,
        )
    }
}
