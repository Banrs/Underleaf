use std::fs;
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde::Serialize;
use texlocal_latex::diff::{DiffLine, compare, edit_to};

use super::actor::{Actor, Core, Timer};
use super::edits::{DocumentEdits, ProjectEdits};
use super::{Msg, Pending};
use crate::changes::{self, ChangesMade};
use crate::messages;
use crate::paths::{Project, RelPath};
use crate::projects::{self, History, Reason, Snapshot, Taken, Written};
use crate::{CoreError, lf, lossy_string};

pub(super) type Then<T> =
    Box<dyn FnOnce(&mut Actor, Option<String>) -> Result<T, CoreError> + Send>;

impl Core {
    pub(super) fn off_thread<T: 'static>(
        &self,
        job: impl FnOnce(&History) -> T + Send + 'static,
        done: impl FnOnce(Option<T>) + Send + 'static,
    ) {
        let open = Arc::clone(&self.writes_history);
        let job = move |history: &History| done(open.load(Ordering::Acquire).then(|| job(history)));
        let _ = self.history.send(Box::new(job));
    }

    /// Runs a job on the project's history, answering no one.
    fn on_history<T: 'static>(&self, job: impl FnOnce(&History, &Project) -> T + Send + 'static) {
        let project = self.project.clone();
        self.off_thread(move |history| job(history, &project), drop);
    }

    pub fn snapshot_soon(&self) {
        self.on_history(|history, project| history.take(project, Taken::Auto));
    }

    /// Notes the session's own writes at or under `paths`, so they aren't taken for changes from outside.
    pub fn wrote(&self, paths: Vec<String>) {
        self.on_history(move |history, project| history.note(project, &paths));
    }

    /// On opening, keeps a version of what changed while the project was closed, then an automatic one.
    pub fn opened_history(&self) {
        self.on_history(|history, project| {
            let _ = history.opened(project);
            history.take(project, Taken::Auto)
        });
    }

    /// Looks for changes from outside TeXLocal at or under `scope`, or anywhere, once files changed on disk. Once
    /// such changes are quiet, the files as they are then are kept.
    pub fn changed_on_disk(&self, scope: Option<Vec<String>>) {
        let tx = self.tx.clone();
        self.on_history(move |history, project| {
            if history.outside(project, scope.as_deref()).unwrap_or(false) {
                // An agent's edits after it get a version of their own.
                let quiet = |actor: &mut Actor| {
                    actor.core.after(Timer::Outside);
                    actor.core.agent_edited = None;
                };
                let _ = tx.send(Msg::Snapshotted(Box::new(quiet)));
            }
        });
    }

    pub fn outside_settled(&self) {
        self.on_history(|history, project| history.settled(project));
    }

    /// Finish the last save and any pending outside version on close. Only a stopped actor
    /// cancels its queued work, since it cannot safely apply more changes.
    pub fn stop_history(&self, closing: bool) {
        if closing {
            self.outside_settled();
        } else {
            self.writes_history.store(false, Ordering::Release);
        }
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

    pub fn history_compare(
        &self,
        id: String,
        path: String,
        agent: bool,
        reply: Pending<Vec<DiffLine>>,
    ) {
        if agent && let Err(refused) = self.agent_text_path(&path) {
            return reply.send(Err(refused));
        }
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

    /// Makes a PDF of what changed since version `from` and moves it to `to`, over a file there unless an agent asked.
    pub fn changes_pdf(
        &mut self,
        from: String,
        to: PathBuf,
        agent: bool,
        reply: Pending<ChangesMade>,
    ) {
        if let Err(err) = self.before_export(agent, &to, "pdf") {
            return reply.send(Err(err));
        }
        let (service, project) = (Arc::clone(&self.core.service), self.core.project.clone());
        let (owner, runtime) = (self.core.children, tokio::runtime::Handle::current());
        let old = move |history: &History| history.files(&from, |_| true);
        self.core.off_thread(old, move |old| {
            runtime.spawn(async move {
                let made = match old.unwrap_or_else(|| Err(super::gone())) {
                    Ok(old) => changes::pdf(&service, owner, &project, old, &to, !agent).await,
                    Err(err) => Err(err),
                };
                reply.send(made);
            });
        });
    }

    pub(super) fn then_on_actor<U: Send + 'static, T: Serialize + 'static>(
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
                        done.and_then(|done| then(actor, done))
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

    /// Runs `then` in turn with the session's other changes to history, after saving a version for `reason`.
    pub fn before<T: Serialize + 'static>(
        &mut self,
        reason: Option<Reason>,
        then: Result<Then<T>, CoreError>,
        reply: Pending<T>,
    ) {
        let then = match then {
            Ok(then) => then,
            Err(err) => return reply.send(Err(err)),
        };
        let project = self.core.project.clone();
        let take = move |history: &History| {
            let Some(reason) = reason else {
                return Ok(None);
            };
            let id = history.take(&project, Taken::Before(reason))?;
            Ok(id.map(|id| id.to_string()))
        };
        self.then_on_actor(take, then, reply);
    }

    /// Puts back files as a version has them, after saving a version. For an agent every file is put back on
    /// disk, as `edit_project` edits it.
    pub fn history_restore(
        &mut self,
        id: String,
        paths: Option<Vec<RelPath>>,
        agent: bool,
        reply: Pending<ProjectEdits>,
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
            // Refused as an agent's other changes are, when the person typed while the version was taken.
            if agent && let Some(path) = actor.docs.dirty_paths().first() {
                return Err(CoreError::conflict(messages::changed_meanwhile(path)));
            }
            let open = actor.text_to_edit()?.filter(|_| !agent);
            let (mut edits, mut others) = (None, Vec::new());
            for (path, bytes) in files {
                match &open {
                    Some(open) if open.path == path => {
                        edits = edit_to(&open.text, &lf(lossy_string(bytes))).map(|edit| {
                            DocumentEdits {
                                path,
                                version: open.version,
                                edits: vec![edit],
                                agent: None,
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
            let written: Vec<Written> = written
                .into_iter()
                .map(|file| Written { file, count: 0 })
                .collect();
            actor.wrote(&written, agent);
            Ok(ProjectEdits {
                edits,
                written,
                snapshot,
            })
        };
        self.then_on_actor(restore, put_back, reply);
    }
}
