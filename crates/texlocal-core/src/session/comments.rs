//! Comments written into the source: the project's threads, and an agent's comments, replies and resolutions, each made
//! as an agent's edit of one file. The app adds, replies and resolves in an open document with the source's own calls.

use std::sync::Arc;
use std::time::SystemTime;

use texlocal_latex::project::{self, FileThreads};
use texlocal_latex::syntax::comments;
use texlocal_latex::syntax::{Text, TextEdit};
use texlocal_latex::{FileKind, file_kind, utf16};

use super::Pending;
use super::actor::Actor;
use super::edits::ProjectEdits;
use super::scans::texts;
use crate::paths::RelPath;
use crate::{CoreError, messages, projects, sys};

pub(crate) enum Commenting {
    Add { text: String, author: String },
    Reply { text: String, author: String },
    Resolve,
}

impl Actor {
    /// The threads of every source file, or of `path`, as the editor has them, unsaved edits included.
    pub fn comments(&self, path: Option<RelPath>, reply: Pending<Vec<FileThreads>>) {
        let (project, facts) = (self.core.project.clone(), Arc::clone(&self.tree.facts));
        let mut docs = self.docs.handles();
        // A document yet to take an agent's change in is read from disk.
        docs.retain(|path, _| !self.docs.reloading(path));
        reply.spawn(move || {
            let mut threads =
                project::threads(&projects::scan_facts(&project, &facts, &texts(&docs))?);
            threads.retain(|file| path.as_ref().is_none_or(|path| file.file == path.0));
            Ok(threads)
        });
    }

    /// Adds a thread above a line, replies to the thread at a line or resolves it, as an agent's edit dated today.
    pub fn agent_comment(
        &mut self,
        path: RelPath,
        line: u32,
        commenting: Commenting,
        reply: Pending<ProjectEdits>,
    ) {
        if let Commenting::Add { text, .. } | Commenting::Reply { text, .. } = &commenting
            && text.trim().is_empty()
        {
            return reply.send(Err(CoreError::bad_request(messages::no_comment_text())));
        }
        let date = today();
        let edit = move |text: &Text| match &commenting {
            Commenting::Add { text: body, author } => {
                comments::add(text, line, author, &date, body)
            }
            Commenting::Reply { text: body, author } => {
                comments::reply(text, line, author, &date, body)
            }
            Commenting::Resolve => comments::resolve(text, line),
        };
        let path = path.0;
        // Refused before a version is taken, when it can't go ahead.
        if let Err(err) = self.commented(&path, line, &edit) {
            return reply.send(Err(err));
        }
        let write = move |actor: &mut Self, snapshot| {
            let text = actor.commented(&path, line, &edit)?;
            let written = vec![actor.write_text(&path, &text, 0)?];
            Ok(ProjectEdits {
                edits: None,
                written,
                snapshot,
            })
        };
        self.as_agent(Ok(Box::new(write)), reply);
    }

    /// The file's text with its comments changed by `edit`.
    fn commented(
        &mut self,
        path: &str,
        line: u32,
        edit: &dyn Fn(&Text) -> Option<TextEdit>,
    ) -> Result<String, CoreError> {
        if file_kind(path) != FileKind::Tex {
            return Err(CoreError::bad_request(messages::not_latex(path)));
        }
        let text = self.agent_text(path)?;
        let mut text = text.ok_or_else(|| CoreError::not_found(messages::not_found()))?;
        let source = Text::new(&text);
        let Some(edit) = edit(&source) else {
            let lines = source.lines.len() as u32;
            let refused = match line {
                1.. if line <= lines => messages::no_comment(path, line),
                _ => messages::no_line(path, line),
            };
            return Err(CoreError::not_found(refused));
        };
        let at = |units: u32| utf16::byte_offset(&text, units as usize).unwrap_or(text.len());
        let range = at(edit.start)..at(edit.start + edit.length);
        text.replace_range(range, &edit.text);
        Ok(text)
    }
}

/// Today's date where the computer is, as a comment writes it.
fn today() -> String {
    let (year, month, day, ..) =
        sys::local_time(SystemTime::now()).unwrap_or((1970, 1, 1, 0, 0, 0));
    format!("{year:04}-{month:02}-{day:02}")
}
