//! What an agent changes in an open project. Every change is made on disk, and an open document takes it as it takes
//! a change on disk: one without edits as an undoable edit, one with edits typed meanwhile by asking. A version is
//! saved before the first of a burst of an agent's edits, so History can undo them.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use texlocal_latex::is_text;
use texlocal_latex::search::Query;
use texlocal_latex::syntax::SymbolKind;

use super::Pending;
use super::actor::{Actor, Timer};
use super::edits::ProjectEdits;
use super::history::Then;
use crate::paths::{self, RelPath};
use crate::projects::{self, Reason, RenameResult, Written};
use crate::{CoreError, lf, lossy_string, messages};

/// How long after an agent's last edit its next one goes without a version of its own, unless the person saved or the
/// disk changed from outside since.
const BURST: Duration = Duration::from_secs(120);

/// The most of one file an agent writes or edits.
const WRITE_MAX: usize = 8 << 20;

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
                && self.docs.check_disk(&mut self.core, &file.file)
            {
                self.closed();
            }
        }
    }

    /// Saves a version before the first of a burst of an agent's edits, then makes them.
    fn as_agent(
        &mut self,
        then: Result<Then<ProjectEdits>, CoreError>,
        reply: Pending<ProjectEdits>,
    ) {
        let fresh = (self.core.agent_edited).is_none_or(|at| at.elapsed() >= BURST);
        let then = then.map(|then| -> Then<ProjectEdits> {
            Box::new(move |actor, snapshot| {
                let edits = then(actor, snapshot)?;
                actor.core.agent_edited = Some(Instant::now());
                Ok(edits)
            })
        });
        self.before(fresh.then_some(Reason::Agent), then, reply);
    }

    /// Where an agent may change `rel`: a path in the project that isn't hidden or in a hidden folder, nor in the
    /// build folder, nor reached through a link that leads out of the project.
    fn agent_path(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let project = &self.core.project;
        let key = paths::rel_key(rel)?;
        let hidden = key.split('/').any(|part| part.starts_with('.'));
        if key.is_empty() || hidden || !projects::shown(project, &key) {
            return Err(CoreError::bad_request(messages::not_writable(rel)));
        }
        let abs = paths::safe_write_path(project, &key)?;
        if !projects::inside(&project.root.canonicalize()?, &abs) {
            return Err(CoreError::bad_request(messages::path_escapes()));
        }
        Ok(abs)
    }

    /// A text file an agent may write.
    fn writable(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let abs = self.agent_path(rel)?;
        if !is_text(rel) || abs.is_dir() {
            return Err(CoreError::bad_request(messages::not_text(rel)));
        }
        Ok(abs)
    }

    /// The file's text on disk once open documents are saved: the editor's text, or newer while the editor is yet to
    /// take an earlier write. `None` when there's no such file.
    fn agent_text(&mut self, path: &str) -> Result<Option<String>, CoreError> {
        self.text_to_edit()?;
        let abs = self.writable(path)?;
        match projects::read_capped(&abs, WRITE_MAX as u64)? {
            Some(bytes) => Ok(Some(lf(lossy_string(bytes)))),
            None if abs.is_file() => Err(CoreError::bad_request(messages::too_large(path))),
            None => Ok(None),
        }
    }

    /// Writes an agent's text with the file's own line endings.
    fn write_text(&mut self, path: &str, text: &str, count: usize) -> Result<Written, CoreError> {
        let abs = self.writable(path)?;
        if text.len() > WRITE_MAX {
            return Err(CoreError::bad_request(messages::too_large(path)));
        }
        let created = !abs.exists();
        let crlf = std::fs::read(&abs).is_ok_and(|bytes| bytes.windows(2).any(|w| w == b"\r\n"));
        let text = lf(text.to_owned());
        let text = if crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        projects::write_creating(&abs, text.as_bytes())?;
        if created {
            self.reload_tree();
        }
        self.core.after(Timer::Symbols);
        let written = Written {
            file: path.to_owned(),
            count,
        };
        self.wrote(std::slice::from_ref(&written), true);
        Ok(written)
    }

    pub fn agent_write(&mut self, path: RelPath, text: String, reply: Pending<ProjectEdits>) {
        let path = path.0;
        // Saved first, so that the person's edits are in a version taken before the agent's.
        if let Err(err) = self.text_to_edit().and_then(|_| self.writable(&path)) {
            return reply.send(Err(err));
        }
        let write = move |actor: &mut Self, snapshot| {
            actor.text_to_edit()?;
            let written = vec![actor.write_text(&path, &text, 0)?];
            Ok(ProjectEdits {
                edits: None,
                written,
                snapshot,
            })
        };
        self.as_agent(Ok(Box::new(write)), reply);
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
        // Refused before a version is taken, when it can't go ahead.
        if let Err(err) = self.replaced(&path, &old, &new, all) {
            return reply.send(Err(err));
        }
        let edit = move |actor: &mut Self, snapshot| {
            let (text, count) = actor.replaced(&path, &old, &new, all)?;
            let written = vec![actor.write_text(&path, &text, count)?];
            Ok(ProjectEdits {
                edits: None,
                written,
                snapshot,
            })
        };
        self.as_agent(Ok(Box::new(edit)), reply);
    }

    /// The file's text with `old` replaced, and how many times: once, unless `all`.
    fn replaced(
        &mut self,
        path: &str,
        old: &str,
        new: &str,
        all: bool,
    ) -> Result<(String, usize), CoreError> {
        let text = self.agent_text(path)?;
        let text = text.ok_or_else(|| CoreError::not_found(messages::not_found()))?;
        match text.matches(old).count() {
            0 => Err(CoreError::not_found(messages::text_not_found(path))),
            1 => Ok((text.replacen(old, new, 1), 1)),
            count if all => Ok((text.replace(old, new), count)),
            count => Err(CoreError::conflict(messages::text_found_often(
                path,
                count.to_string(),
            ))),
        }
    }

    pub fn agent_rename(
        &mut self,
        kind: SymbolKind,
        from: String,
        to: String,
        reply: Pending<ProjectEdits>,
    ) {
        let rename = self.rename_symbol(kind, from, to, true);
        self.as_agent(rename, reply);
    }

    pub fn agent_replace(&mut self, query: Query, to: String, reply: Pending<ProjectEdits>) {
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
