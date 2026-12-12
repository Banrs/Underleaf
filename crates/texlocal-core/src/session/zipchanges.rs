use std::path::PathBuf;

use texlocal_latex::diff::{DiffLine, edit_to};

use super::Pending;
use super::actor::Actor;
use super::edits::{DocumentEdits, ProjectEdits};
use super::scans::texts;
use crate::paths::{RelPath, within};
use crate::projects::{History, Reason, Taken, Written};
use crate::zipchanges::{self, Accepted, ZipChanges};
use crate::{CoreError, lf, messages, settings};

impl Actor {
    /// How a zip differs from the project as the editor has it, unsaved edits and all. Nothing is saved or written.
    pub fn zip_compare(&self, zip: PathBuf, reply: Pending<ZipChanges>) {
        let (project, docs) = (self.core.project.clone(), self.docs.handles());
        reply.spawn(move || zipchanges::changes(&project, &zip, &texts(&docs)));
    }

    pub fn zip_diff(&self, zip: PathBuf, path: String, reply: Pending<Vec<DiffLine>>) {
        let edited = self.docs.get(&path).map(|doc| doc.doc.snapshot().0);
        let project = self.core.project.clone();
        reply.spawn(move || zipchanges::diff(&project, &zip, &path, edited));
    }

    /// Brings in the files chosen of a zip, after saving a version: those the zip has are written as it has them,
    /// the shown document's as an edit for the editor, and those it lacks go to the Trash. The zip is read once,
    /// before the version, so one that no longer holds what was compared changes nothing and saves none.
    pub fn zip_accept(
        &mut self,
        zip: PathBuf,
        paths: Vec<RelPath>,
        compared: String,
        reply: Pending<ProjectEdits>,
    ) {
        if let Err(err) = self.text_to_edit() {
            return reply.send(Err(err));
        }
        let project = self.core.project.clone();
        let read = move |history: &History| {
            let accepted = zipchanges::accepted(&project, &zip, &paths, &compared)?;
            let snapshot = history.take(&project, Taken::Before(Reason::ZipChanges))?;
            Ok((accepted, snapshot.map(|id| id.to_string())))
        };
        let bring_in = move |actor: &mut Self, (accepted, snapshot): (Accepted, _)| {
            let open = actor.text_to_edit()?;
            let project = actor.core.project.clone();
            let main = settings::read_settings(&project.settings).main_file;
            if accepted.trash.iter().any(|path| within(&main, path)) {
                return Err(CoreError::conflict(messages::main_file_trash()));
            }
            let (mut edits, mut others) = (None, Vec::new());
            for (path, bytes) in accepted.write {
                match &open {
                    Some(open) if open.path == path => {
                        let text = String::from_utf8(bytes)
                            .ok()
                            .filter(|s| !s.contains('\0'))
                            .ok_or_else(|| CoreError::bad_request(messages::not_text(&path)))?;
                        edits = edit_to(&open.text, &lf(text)).map(|edit| DocumentEdits {
                            path,
                            version: open.version,
                            edits: vec![edit],
                            agent: None,
                        });
                    }
                    _ => others.push((path, bytes)),
                }
            }
            let trashed = zipchanges::trash(&project, accepted.trash)?;
            let written = zipchanges::write(&project, others)
                .inspect_err(|_| zipchanges::put_back(&project, &trashed))?;
            for (path, _) in &trashed {
                if matches!(&actor.docs.open, Some(open) if within(open, path))
                    && let Some(main) = actor.tree.main.clone()
                {
                    let _ = actor.open_file(&main);
                }
                for doc in actor.docs.within(path) {
                    actor.close_doc(&doc, false);
                }
            }
            let changed = written
                .into_iter()
                .chain(trashed.into_iter().map(|(path, _)| path));
            let written: Vec<Written> = changed.map(|file| Written { file, count: 0 }).collect();
            if !written.is_empty() {
                actor.reload_tree();
            }
            actor.wrote(&written, false);
            Ok(ProjectEdits {
                edits,
                written,
                snapshot,
            })
        };
        self.then_on_actor(read, bring_in, reply);
    }
}
