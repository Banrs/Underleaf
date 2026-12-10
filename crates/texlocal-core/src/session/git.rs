//! Git for an open project. Each request runs git off the actor once the open documents are saved; one that changes
//! files saves a version first, then has the documents and the tree take what changed as they take a change on disk.

use std::future::Future;

use serde::Serialize;

use super::actor::Actor;
use super::watch::Change;
use super::{Msg, Pending};
use crate::CoreError;
use crate::git::{Git, GitState};
use crate::projects::{History, Reason, Taken};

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
