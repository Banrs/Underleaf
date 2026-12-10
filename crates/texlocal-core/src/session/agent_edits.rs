//! What an agent changes in an open project. Its edits go to disk and reach the editor as a change on disk does: an
//! open document without edits takes them as an undoable edit, one with edits typed meanwhile asks. A version is
//! saved before the first of a burst of an agent's edits, so History can undo them.

use std::fs;
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::search::Query;
use texlocal_latex::syntax::{SymbolKind, TextEdit};
use texlocal_latex::{is_text, utf16};

use super::Pending;
use super::actor::{Actor, Timer};
use super::edits::{AddedCitation, ProjectEdits};
use super::history::Then;
use crate::paths::{self, RelPath};
use crate::projects::{self, Reason, Written};
use crate::{CoreError, lf, lossy_string, messages};

/// How long after an agent's last edit its next one goes without a version of its own.
const BURST: Duration = Duration::from_secs(120);

/// The most of one file an agent writes or edits.
const WRITE_MAX: usize = 8 << 20;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentChange {
    // The files written, each with how many places changed in it; 0 for a file written whole.
    pub written: Vec<Written>,
    // The version saved before the change, when one was.
    pub version: Option<String>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentCitation {
    pub key: String,
    pub file: String,
    // Whether the bibliography had the entry already.
    pub had: bool,
    // The version saved before the entry was added, when one was.
    pub version: Option<String>,
}

impl Actor {
    /// Takes a version before the first of a burst of an agent's edits, then makes them and writes them to disk.
    fn as_agent(
        &mut self,
        then: Result<Then<ProjectEdits>, CoreError>,
        reply: Pending<AgentChange>,
    ) {
        let fresh = self.agent_edited.is_none_or(|at| at.elapsed() >= BURST);
        let then = then.map(|then| -> Then<AgentChange> {
            Box::new(move |actor, snapshot| {
                let edits = then(actor, snapshot)?;
                actor.agent_edited = Some(Instant::now());
                actor.applied(edits)
            })
        });
        if fresh {
            self.before(Reason::Agent, then, reply);
        } else {
            self.without_version(then, reply);
        }
    }

    /// Writes an edit planned for the document shown, which an app would have applied, to disk.
    fn applied(&mut self, edits: ProjectEdits) -> Result<AgentChange, CoreError> {
        let mut written = edits.written;
        if let Some(doc) = edits.edits {
            // Planned against the editor's text while the disk has a newer one.
            if self.docs.reloading(&doc.path) {
                return Err(CoreError::conflict(messages::changed_meanwhile(&doc.path)));
            }
            let open = self.docs.get(&doc.path).map(|open| open.doc.snapshot());
            let Some((text, _)) = open.filter(|(_, version)| *version == doc.version) else {
                return Err(CoreError::conflict(messages::changed_meanwhile(&doc.path)));
            };
            let text = applying(&text, &doc.edits)
                .ok_or_else(|| CoreError::conflict(messages::changed_meanwhile(&doc.path)))?;
            self.write_text(&doc.path, &text)?;
            written.push(Written {
                file: doc.path,
                count: doc.edits.len(),
            });
        }
        Ok(AgentChange {
            written,
            version: edits.snapshot,
        })
    }

    /// The file's text as the editor has it once open documents are saved, or `None` when there's no such file.
    fn agent_text(&mut self, path: &str) -> Result<Option<String>, CoreError> {
        self.text_to_edit()?;
        // Until the editor takes an earlier write, the disk has the newer text.
        if let Some(doc) = self.docs.get(path).filter(|_| !self.docs.reloading(path)) {
            return Ok(Some(doc.doc.snapshot().0));
        }
        let abs = self.writable(path)?;
        match projects::read_capped(&abs, WRITE_MAX as u64)? {
            Some(bytes) => Ok(Some(lf(lossy_string(bytes)))),
            None if abs.is_file() => Err(CoreError::bad_request(messages::too_large(path))),
            None => Ok(None),
        }
    }

    /// Where an agent may write `path`: a text file shown in the project, not reached through a link that leads out
    /// of it.
    fn writable(&self, path: &str) -> Result<std::path::PathBuf, CoreError> {
        let project = &self.core.project;
        if !is_text(path) {
            return Err(CoreError::bad_request(messages::not_text(path)));
        }
        if !projects::shown(project, path) {
            return Err(CoreError::bad_request(messages::not_writable(path)));
        }
        let abs = paths::safe_write_path(project, path)?;
        let root = project.root.canonicalize()?;
        let mut existing = abs.as_path();
        while !existing.exists() {
            existing = existing.parent().unwrap_or(&project.root);
        }
        if !existing.canonicalize()?.starts_with(&root) || abs.is_symlink() {
            return Err(CoreError::bad_request(messages::path_escapes()));
        }
        if abs.is_dir() {
            return Err(CoreError::bad_request(messages::not_text(path)));
        }
        Ok(abs)
    }

    /// Writes an agent's text to disk with the file's own line endings, and lets the editor take it.
    fn write_text(&mut self, path: &str, text: &str) -> Result<(), CoreError> {
        let abs = self.writable(path)?;
        if text.len() > WRITE_MAX {
            return Err(CoreError::bad_request(messages::too_large(path)));
        }
        let created = !abs.exists();
        let crlf = fs::read(&abs).is_ok_and(|bytes| bytes.windows(2).any(|pair| pair == b"\r\n"));
        let text = lf(text.to_owned());
        let text = if crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        };
        projects::write_creating(&abs, text.as_bytes())?;
        self.core.wrote(Some(vec![path.to_owned()]));
        if self.docs.contains_key(path) && self.docs.check_disk(&mut self.core, path) {
            self.closed();
        }
        if created {
            self.reload_tree();
        }
        self.core.after(Timer::Symbols);
        Ok(())
    }

    pub fn agent_write(&mut self, path: RelPath, text: String, reply: Pending<AgentChange>) {
        let path = path.0;
        if let Err(err) = self.writable(&path) {
            return reply.send(Err(err));
        }
        let write = move |actor: &mut Self, snapshot| {
            // Saved first, so the version before has every edit, and the document takes the text as a reload.
            actor.text_to_edit()?;
            actor.write_text(&path, &text)?;
            let written = vec![Written {
                file: path,
                count: 0,
            }];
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
        reply: Pending<AgentChange>,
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
            actor.write_text(&path, &text)?;
            let written = vec![Written { file: path, count }];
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
        let text = self
            .agent_text(path)?
            .ok_or_else(|| CoreError::not_found(messages::not_found()))?;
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
        reply: Pending<AgentChange>,
    ) {
        let rename = self.rename_symbol(kind, from, to);
        self.as_agent(rename, reply);
    }

    pub fn agent_replace(&mut self, query: Query, to: String, reply: Pending<AgentChange>) {
        let replace = self.replace(query, to);
        self.as_agent(replace, reply);
    }

    pub fn agent_restore(
        &mut self,
        id: String,
        paths: Option<Vec<RelPath>>,
        reply: Pending<AgentChange>,
    ) {
        self.history_restore_then(id, paths, |actor, edits| actor.applied(edits), reply);
    }

    pub fn agent_add_reference(&mut self, id: &str, reply: Pending<AgentCitation>) {
        let finish = |actor: &mut Self, added: AddedCitation| {
            let had = added.edits.is_none();
            let version = match added.edits {
                Some(edits) => actor.applied(edits)?.version,
                None => None,
            };
            Ok(AgentCitation {
                key: added.key,
                file: added.file,
                had,
                version,
            })
        };
        self.add_reference_then(id, Box::new(finish), reply);
    }
}

/// `text` with edits planned against it, in UTF-16 units, applied; `None` when one doesn't fit.
fn applying(text: &str, edits: &[TextEdit]) -> Option<String> {
    let mut edits: Vec<&TextEdit> = edits.iter().collect();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.start));
    let mut text = text.to_owned();
    for edit in edits {
        let start = utf16::byte_offset(&text, edit.start as usize)?;
        let end = utf16::byte_offset(&text, (edit.start + edit.length) as usize)?;
        text.replace_range(start..end, &edit.text);
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_counted_in_utf16_units_are_applied_from_the_last() {
        let edit = |start, length, text: &str| TextEdit {
            start,
            length,
            text: text.into(),
        };
        let edits = [edit(0, 1, "B"), edit(4, 2, "x")];
        assert_eq!(applying("a é 😀!", &edits).as_deref(), Some("B é x!"));
        assert_eq!(applying("ab", &[edit(1, 5, "")]), None);
    }
}
