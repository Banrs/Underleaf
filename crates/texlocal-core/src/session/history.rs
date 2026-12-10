use std::fs;
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde::Serialize;
use texlocal_latex::diff::{DiffLine, compare, edit_to};

use super::actor::{Actor, Core, Timer};
use super::edits::{DocumentEdits, ProjectEdits};
use super::{Msg, Pending};
use crate::messages;
use crate::paths::RelPath;
use crate::projects::{self, History, Reason, Snapshot, Taken, Written};
use crate::{CoreError, lf, lossy_string};

pub(super) type Then<T> =
    Box<dyn FnOnce(&mut Actor, Option<String>) -> Result<T, CoreError> + Send>;

impl Core {
    fn off_thread<T: 'static>(
        &self,
        job: impl FnOnce(&History) -> T + Send + 'static,
        done: impl FnOnce(Option<T>) + Send + 'static,
    ) {
        let open = Arc::clone(&self.writes_history);
        let job = move |history: &History| done(open.load(Ordering::Acquire).then(|| job(history)));
        let _ = self.history.send(Box::new(job));
    }

    pub fn snapshot_soon(&self) {
        let project = self.project.clone();
        self.off_thread(move |history| history.take(&project, Taken::Auto), drop);
    }

    /// Notes the session's own writes, at `paths` or anywhere, so they aren't taken for changes from outside.
    pub fn wrote(&self, paths: Option<Vec<String>>) {
        let project = self.project.clone();
        self.off_thread(
            move |history| history.note(&project, paths.as_deref()),
            drop,
        );
    }

    /// On opening, keeps a version of what changed while the project was closed, then an automatic one.
    pub fn opened_history(&self) {
        let project = self.project.clone();
        let opened = move |history: &History| {
            let _ = history.opened(&project);
            history.take(&project, Taken::Auto)
        };
        self.off_thread(opened, drop);
    }

    /// Looks for changes from outside TeXLocal once files changed on disk, and keeps the result once they are quiet.
    pub fn changed_on_disk(&mut self) {
        let project = self.project.clone();
        self.off_thread(move |history| history.outside(&project), drop);
        self.after(Timer::Outside);
    }

    pub fn outside_settled(&self) {
        let project = self.project.clone();
        self.off_thread(move |history| history.settled(&project), drop);
    }

    pub fn stop_history(&self) {
        self.writes_history.store(false, Ordering::Release);
        let (done, drained) = std::sync::mpsc::channel::<()>();
        let _ = self.history.send(Box::new(move |_| drop(done)));
        let _ = drained.recv();
    }
}

impl Actor {
    fn beside<T: Serialize + 'static>(
        &self,
        job: impl FnOnce(&History) -> Result<T, CoreError> + Send + 'static,
        reply: Pending<T>,
    ) {
        self.core.off_thread(job, |done| {
            reply.send(done.unwrap_or_else(|| Err(super::gone())));
        });
    }

    pub fn history_list(&self, reply: Pending<Vec<Snapshot>>) {
        self.beside(History::list, reply);
    }

    pub fn history_save(&mut self, name: String, reply: Pending<Option<Snapshot>>) {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return reply.send(Err(CoreError::bad_request(messages::version_needs_name())));
        }
        if let Err(err) = self.docs.save_first(&mut self.core) {
            return reply.send(Err(err));
        }
        let project = self.core.project.clone();
        let save = move |history: &History| {
            history.take(&project, Taken::Named(name))?;
            Ok(history.list()?.into_iter().next())
        };
        self.then_on_actor(save, |_, saved| Ok(saved), reply);
    }

    pub fn history_compare(&self, id: String, path: String, reply: Pending<Vec<DiffLine>>) {
        if !texlocal_latex::is_text(&path) {
            let refused = CoreError::bad_request(messages::only_text_compared());
            return reply.send(Err(refused));
        }
        let edited = self.docs.get(&path).map(|doc| doc.doc.snapshot().0);
        let abs = self.core.project.root.join(&path);
        let compared = move |history: &History| {
            let text = |bytes| lf(lossy_string(bytes));
            let old = history.files(&id, |p| p == path)?.pop();
            let new = match edited {
                Some(text) => text,
                None => match fs::read(abs) {
                    Err(err) if err.kind() == ErrorKind::NotFound => String::new(),
                    read => text(read?),
                },
            };
            Ok(compare(
                &old.map_or(String::new(), |(_, bytes)| text(bytes)),
                &new,
            ))
        };
        self.beside(compared, reply);
    }

    fn then_on_actor<U: Send + 'static, T: Serialize + 'static>(
        &mut self,
        job: impl FnOnce(&History) -> Result<U, CoreError> + Send + 'static,
        then: impl FnOnce(&mut Self, U) -> Result<T, CoreError> + Send + 'static,
        reply: Pending<T>,
    ) {
        if self.snapshots > 0 {
            let queued = move |actor: &mut Self| actor.then_on_actor(job, then, reply);
            return self.queued.push_back(Box::new(queued));
        }
        if !self.core.writes_history.load(Ordering::Acquire) {
            return reply.send(Err(super::stopped()));
        }
        self.snapshots += 1;
        let tx = self.core.tx.clone();
        let job = move |history: &History| {
            catch_unwind(AssertUnwindSafe(|| job(history))).unwrap_or_else(|_| Err(super::failed()))
        };
        self.core.off_thread(job, move |done| {
            let finish = move |actor: &mut Self| {
                actor.snapshots -= 1;
                reply.send(match done {
                    Some(done) if actor.core.writes_history.load(Ordering::Acquire) => {
                        let done = done.and_then(|done| then(actor, done));
                        // What it wrote is TeXLocal's own.
                        actor.core.wrote(None);
                        done
                    }
                    _ => Err(super::stopped()),
                });
                if let Some(next) = actor.queued.pop_front() {
                    next(actor);
                }
            };
            let _ = tx.send(Msg::Snapshotted(Box::new(finish)));
        });
    }

    pub fn before<T: Serialize + 'static>(
        &mut self,
        reason: Reason,
        then: Result<Then<T>, CoreError>,
        reply: Pending<T>,
    ) {
        let then = match then {
            Ok(then) => then,
            Err(err) => return reply.send(Err(err)),
        };
        let project = self.core.project.clone();
        let take = move |history: &History| {
            let id = history.take(&project, Taken::Before(reason))?;
            Ok(id.map(|id| id.to_string()))
        };
        self.then_on_actor(take, then, reply);
    }

    /// Runs `then` in turn with the session's other changes to history, without a version before it.
    pub fn without_version<T: Serialize + 'static>(
        &mut self,
        then: Result<Then<T>, CoreError>,
        reply: Pending<T>,
    ) {
        match then {
            Ok(then) => self.then_on_actor(|_| Ok(None), then, reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    pub fn history_restore(
        &mut self,
        id: String,
        paths: Option<Vec<RelPath>>,
        reply: Pending<ProjectEdits>,
    ) {
        self.history_restore_then(id, paths, |_, edits| Ok(edits), reply);
    }

    /// Restores as `history_restore` does, then answers with what `finish` makes of the edits.
    pub fn history_restore_then<T: Serialize + 'static>(
        &mut self,
        id: String,
        paths: Option<Vec<RelPath>>,
        finish: impl FnOnce(&mut Self, ProjectEdits) -> Result<T, CoreError> + Send + 'static,
        reply: Pending<T>,
    ) {
        if let Err(err) = self.text_to_edit() {
            return reply.send(Err(err));
        }
        let project = self.core.project.clone();
        let restore = move |history: &History| {
            let chosen = |path: &str| {
                paths
                    .as_ref()
                    .is_none_or(|paths| paths.iter().any(|p| p.0 == path))
            };
            let files = history.files(&id, chosen)?;
            let snapshot = history.take(&project, Taken::Before(Reason::Restore))?;
            Ok((files, snapshot.map(|id| id.to_string())))
        };
        let put_back = move |actor: &mut Self, (files, snapshot): (Vec<(String, Vec<u8>)>, _)| {
            let open = actor.text_to_edit()?;
            let (mut edits, mut others) = (None, Vec::new());
            for (path, bytes) in files {
                match &open {
                    Some(open) if open.path == path => {
                        edits = edit_to(&open.text, &lf(lossy_string(bytes))).map(|edit| {
                            DocumentEdits {
                                path,
                                version: open.version,
                                edits: vec![edit],
                            }
                        });
                    }
                    _ => others.push((path, bytes)),
                }
            }
            let written = projects::put_back(&actor.core.project, others)?;
            if !written.is_empty() {
                actor.reload_tree();
            }
            let written = written.into_iter().map(|file| Written { file, count: 0 });
            let edits = ProjectEdits {
                edits,
                written: written.collect(),
                snapshot,
            };
            finish(actor, edits)
        };
        self.then_on_actor(restore, put_back, reply);
    }
}
