//! What an agent changes in an open project. Every change is made on disk, and an open document takes it as it takes
//! a change on disk: one without edits as an undoable edit, one with edits typed meanwhile by asking. A version is
//! saved before the first of a burst of an agent's edits, so History can undo them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::is_text;
use texlocal_latex::logparse::Fix;
use texlocal_latex::search::Query;

use super::Pending;
use super::actor::{Actor, Timer};
use super::agent::FILE_MAX;
use super::edits::ProjectEdits;
use super::history::Then;
use crate::changes::ChangesMade;
use crate::convert::ExportedDocument;
use crate::import::{self, ImportConflict, Imported};
use crate::paths::{self, RelPath};
use crate::projects::{self, Reason, RenameResult, Written};
use crate::settings::{Engine, SettingsPatch};
use crate::zipexport::ExportedSubmission;
use crate::{CoreError, lf, messages, newline, packages, sys};

/// How long after an agent's last edit its next one goes without a version of its own, unless the person saved or the
/// disk changed from outside since.
const BURST: Duration = Duration::from_secs(120);

impl Actor {
    /// Notes the session's own writes to files, so they aren't taken for changes from outside, and has the open
    /// documents among them take their text from disk when an agent wrote it.
    pub fn wrote(&mut self, written: &[Written], agent: bool) {
        if written.is_empty() {
            return;
        }
        self.core
            .wrote(written.iter().map(|w| w.file.clone()).collect());
        for file in written.iter().filter(|_| agent) {
            if self.docs.contains_key(&file.file)
                && self.docs.check_disk(&mut self.core, &file.file, true)
            {
                self.closed();
            }
        }
    }

    /// Saves a version before the first of a burst of an agent's edits, then makes them.
    pub(super) fn as_agent<T: Serialize + 'static>(
        &mut self,
        then: Result<Then<T>, CoreError>,
        reply: Pending<T>,
    ) {
        let fresh = (self.core.agent_edited).is_none_or(|at| at.elapsed() >= BURST);
        let then = then.map(|then| -> Then<T> {
            Box::new(move |actor, snapshot| {
                if let Some(path) = actor.docs.dirty_paths().first() {
                    return Err(CoreError::conflict(messages::changed_meanwhile(path)));
                }
                let edits = then(actor, snapshot)?;
                actor.core.agent_edited = Some(Instant::now());
                Ok(edits)
            })
        });
        self.before(fresh.then_some(Reason::Agent), then, reply);
    }

    /// Where an agent may change `rel`: a path in the project that isn't hidden or in a hidden folder, nor in the
    /// build folder, nor reached through a link that leads out of the project.
    pub(super) fn agent_path(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let project = &self.core.project;
        let key = paths::rel_key(rel)?;
        let hidden = key.split('/').any(|part| part.starts_with('.'));
        if hidden || !projects::shown(project, &key) {
            return Err(CoreError::bad_request(messages::not_writable(rel)));
        }
        let abs = project.root.join(&key);
        if !projects::inside(&project.root.canonicalize()?, &abs) {
            return Err(CoreError::bad_request(messages::leads_out(rel)));
        }
        Ok(abs)
    }

    /// Read the original bytes before *any* single-file edit, including a complete rewrite. A lossy
    /// conversion could destroy text, and History cannot recover an oversized original.
    fn original(&self, path: &str) -> Result<Option<String>, CoreError> {
        let abs = self.agent_text_path(path)?;
        match projects::read_capped(&abs, FILE_MAX as u64)? {
            Some(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| CoreError::bad_request(messages::not_utf8_file(path))),
            None if abs.is_file() => Err(CoreError::bad_request(messages::too_large(path))),
            None => Ok(None),
        }
    }

    pub(super) fn agent_text(&mut self, path: &str) -> Result<String, CoreError> {
        self.text_to_edit()?;
        self.original(path)?
            .map(lf)
            .ok_or_else(|| CoreError::not_found(messages::not_found()))
    }

    /// Plan once before taking a version, then write only if that file is still current.
    pub(super) fn change_file(
        &mut self,
        path: String,
        change: impl FnOnce(Option<String>) -> Result<(String, usize), CoreError>,
        reply: Pending<ProjectEdits>,
    ) {
        let plan = || -> Result<Then<ProjectEdits>, CoreError> {
            self.text_to_edit()?;
            let original = self.original(&path)?;
            let (text, count) = change(original.clone().map(lf))?;
            let text = match original.as_deref().map(newline) {
                None | Some("\n") => text,
                Some(ending) => text.replace('\n', ending),
            };
            if text.len() > FILE_MAX {
                return Err(CoreError::bad_request(messages::too_large(&path)));
            }
            Ok(Box::new(move |actor, snapshot| {
                if actor.original(&path)? != original {
                    return Err(CoreError::conflict(messages::changed_on_disk(&path)));
                }
                projects::write_creating(&actor.core.project.root.join(&path), text.as_bytes())?;
                if original.is_none() {
                    actor.reload_tree();
                }
                actor.core.after(Timer::Symbols);
                let written = vec![Written { file: path, count }];
                actor.wrote(&written, true);
                Ok(ProjectEdits {
                    edits: None,
                    written,
                    snapshot,
                })
            }))
        };
        let edit = plan();
        self.as_agent(edit, reply);
    }

    pub fn agent_edit(
        &mut self,
        path: RelPath,
        old: String,
        new: String,
        all: bool,
        reply: Pending<ProjectEdits>,
    ) {
        let (path, old, new) = (path.0, lf(old), lf(new));
        if old.is_empty() {
            return reply.send(Err(CoreError::bad_request(messages::nothing_to_replace())));
        }
        self.change_file(
            path.clone(),
            |text| {
                let text = text.ok_or_else(|| CoreError::not_found(messages::not_found()))?;
                let count = text.matches(&old).count();
                if count == 0 {
                    return Err(CoreError::not_found(messages::text_not_found(&path)));
                }
                if count > 1 && !all {
                    return Err(CoreError::conflict(messages::text_found_often(
                        &path,
                        count.to_string(),
                    )));
                }
                // Check the expansion before allocating it.
                if new.len().saturating_sub(old.len()) > (FILE_MAX - text.len()) / count {
                    return Err(CoreError::bad_request(messages::too_large(&path)));
                }
                Ok((text.replace(&old, &new), count))
            },
            reply,
        );
    }

    /// Replaces every match, with a version before, unless there's none: then nothing is saved or changed.
    pub fn agent_replace(&mut self, query: Query, to: String, reply: Pending<ProjectEdits>) {
        let found = |_: &str, text: &str| query.places(text);
        let saved = self.text_to_edit();
        let any = saved.and_then(|_| {
            projects::search_project(&self.core.project, &HashMap::new(), &is_text, &found, 1)
        });
        match any {
            Ok(none) if none.is_empty() => return reply.send(Ok(ProjectEdits::default())),
            Err(err) => return reply.send(Err(err)),
            Ok(_) => {}
        }
        let replace = self.replace(query, to, true);
        self.as_agent(replace, reply);
    }

    pub fn agent_move(&mut self, from: &str, to: &str) -> Result<Option<RenameResult>, CoreError> {
        self.agent_path(from)?;
        self.agent_path(to)?;
        self.rename(from, to)
    }

    pub fn agent_trash(&mut self, path: &str) -> Result<Option<PathBuf>, CoreError> {
        self.agent_path(path)?;
        self.trash(path)
    }

    pub fn agent_create_folder(&mut self, path: &str) -> Result<String, CoreError> {
        self.agent_path(path)?;
        let path = path.trim_matches('/');
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        self.create_entry(folder, name, true)
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct AgentFixed {
    // What adding a package changed, with the version before it.
    edits: Option<ProjectEdits>,
    // The TeX Live package installed.
    installed: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct AgentImported {
    #[serde(flatten)]
    imported: Imported,
    // The version taken before files were replaced.
    snapshot: Option<String>,
}

impl Actor {
    /// Applies a fix a build offered, but never turns shell escape on.
    pub fn agent_fix(&mut self, fix: Fix, reply: Pending<AgentFixed>) {
        match fix {
            Fix::ShellEscape => {
                let refused = messages::shell_escape_not_for_agents();
                reply.send(Err(CoreError::bad_request(refused)));
            }
            Fix::AddPackage(name) => {
                let add = self.add_package(name, true).map(|add| -> Then<AgentFixed> {
                    Box::new(|actor, snapshot| {
                        let edits = add(actor, snapshot)?;
                        Ok(AgentFixed {
                            edits: Some(edits),
                            installed: None,
                        })
                    })
                });
                self.as_agent(add, reply);
            }
            Fix::Xelatex => {
                let patch = SettingsPatch {
                    engine: Some(Engine::Xelatex),
                    ..SettingsPatch::default()
                };
                let done = AgentFixed {
                    edits: None,
                    installed: None,
                };
                reply.send(self.set_settings(&patch, false).map(|()| done));
            }
            Fix::Install(file) => {
                let (service, children) = (Arc::clone(&self.core.service), self.core.children);
                tokio::spawn(async move {
                    let path = service.tool_paths().0;
                    let installed =
                        packages::install_package(&service.processes, children, &file, &path).await;
                    reply.send(installed.map(|package| AgentFixed {
                        edits: None,
                        installed: Some(package),
                    }));
                });
            }
        }
    }

    /// Copies files from the computer into a folder of the project that an agent may change. A clash is answered with
    /// what clashes, unless `conflict` says what to do; a version is saved before files are replaced.
    pub fn agent_import(
        &mut self,
        folder: &str,
        paths: Vec<PathBuf>,
        conflict: Option<ImportConflict>,
        reply: Pending<AgentImported>,
    ) {
        let folder = folder.trim_matches('/').to_owned();
        let checked = || -> Result<(), CoreError> {
            if !folder.is_empty() && self.agent_path(&folder)?.is_file() {
                return Err(CoreError::bad_request(messages::not_a_folder(&folder)));
            }
            match paths.iter().find(|path| !path.is_absolute()) {
                Some(path) => Err(CoreError::bad_request(messages::not_absolute(
                    path.display(),
                ))),
                None => Ok(()),
            }
        };
        if let Err(err) = checked() {
            return reply.send(Err(err));
        }
        let import = move |actor: &mut Self, snapshot| {
            let allowed = |rel: &str| actor.agent_path(rel).map(drop);
            let project = &actor.core.project;
            let imported = import::import_files(project, &folder, &paths, conflict, allowed)?;
            let written: Vec<Written> = (imported.paths.iter())
                .map(|file| Written {
                    file: file.clone(),
                    count: 0,
                })
                .collect();
            actor.wrote(&written, true);
            actor.reload_tree();
            Ok(AgentImported { imported, snapshot })
        };
        if conflict == Some(ImportConflict::Replace) {
            let saved = self.text_to_edit().map(|_| Box::new(import) as Then<_>);
            self.as_agent(saved, reply);
        } else {
            reply.send(import(self, None));
        }
    }

    /// Puts back from the Trash what an agent moved there.
    pub fn agent_put_back(&mut self, path: &str, trashed: &Path) -> Result<(), CoreError> {
        self.agent_path(path)?;
        if !sys::in_trash(trashed) {
            let refused = messages::not_in_trash(trashed.display());
            return Err(CoreError::bad_request(refused));
        }
        self.put_back(path, trashed)
    }

    /// Exports the project as a zip to a new file, never over one, nor where in the project an agent may not write.
    /// The zip is moved into place only if nothing is there by then.
    pub fn agent_export(&mut self, dest: PathBuf, for_arxiv: bool, reply: Pending<()>) {
        match self.agent_destination(&dest, "zip") {
            Ok(()) => self.export(dest, for_arxiv, false, reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Exports the project as a Word file, by the zip export's rules.
    pub fn agent_export_docx(&mut self, to: PathBuf, reply: Pending<ExportedDocument>) {
        match self.agent_destination(&to, "docx") {
            Ok(()) => self.export_docx(to, false, reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Exports a copy for a journal, by the zip export's rules.
    pub fn agent_export_submission(
        &mut self,
        dest: PathBuf,
        anonymous: bool,
        reply: Pending<ExportedSubmission>,
    ) {
        match self.agent_destination(&dest, "zip") {
            Ok(()) => self.export_submission(dest, anonymous, false, reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Makes a PDF of what changed since a version, by the zip export's rules for where it goes.
    pub fn agent_changes_pdf(&mut self, from: String, to: PathBuf, reply: Pending<ChangesMade>) {
        match self.agent_destination(&to, "pdf") {
            Ok(()) => self.changes_pdf(from, to, false, reply),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Refuses an export's destination that isn't a full path ending in `extension`, or is where in the project an
    /// agent may not write.
    fn agent_destination(&self, dest: &Path, extension: &str) -> Result<(), CoreError> {
        let named = (dest.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case(extension));
        let named = named && dest.is_absolute();
        let (Some(parent), Some(name), true) = (dest.parent(), dest.file_name(), named) else {
            let refused = messages::not_an_export_path(dest.display(), extension);
            return Err(CoreError::bad_request(refused));
        };
        let root = self.core.project.root.canonicalize();
        if let (Ok(root), Ok(parent)) = (root, parent.canonicalize())
            && let Ok(within) = parent.strip_prefix(&root)
        {
            self.agent_path(&within.join(name).to_string_lossy())?;
        }
        Ok(())
    }
}
