//! Comments written into the source: the project's threads, an agent's comments, replies and resolutions, each made
//! as an agent's edit of one file, and a thread turned into `todonotes`, which can reach the preamble in another file.
//! The app adds, replies and resolves in an open document with the source's own calls.

use std::sync::Arc;
use std::time::SystemTime;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::facts::Facts;
use texlocal_latex::project::{self, FileThreads, Loading, Scan};
use texlocal_latex::syntax::comments::{self, TODONOTES};
use texlocal_latex::syntax::{Text, TextEdit};
use texlocal_latex::{FileKind, file_kind, utf16};

use super::Pending;
use super::actor::Actor;
use super::edits::ProjectEdits;
use super::history::Then;
use super::scans::{current_text, texts};
use crate::paths::RelPath;
use crate::projects::{Reason, Replacements};
use crate::{CoreError, messages, projects, sys};

pub(crate) enum Commenting {
    Add { text: String, author: String },
    Reply { text: String, author: String },
    Resolve,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TodoNotes {
    #[serde(flatten)]
    edits: ProjectEdits,
    // The file `\usepackage{todonotes}` was added to, when the document didn't load it.
    added_to: Option<String>,
    // Set when the document doesn't load `todonotes` and no file it reads has a preamble to add it to.
    needs_package: bool,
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
        let mut text = self.thread_text(path, true)?;
        let source = Text::new(&text);
        let edit = edit(&source).ok_or_else(|| no_thread(path, line, &source))?;
        let at = |units: u32| utf16::byte_offset(&text, units as usize).unwrap_or(text.len());
        let range = at(edit.start)..at(edit.start + edit.length);
        text.replace_range(range, &edit.text);
        Ok(text)
    }

    /// A LaTeX file's text once every edit is saved; for an agent, only of a file it may write.
    fn thread_text(&mut self, path: &str, agent: bool) -> Result<String, CoreError> {
        if file_kind(path) != FileKind::Tex {
            return Err(CoreError::bad_request(messages::not_latex(path)));
        }
        let text = match agent {
            true => self.agent_text(path)?,
            false => {
                self.text_to_edit()?;
                current_text(&self.docs.handles(), &self.core.project.root, path)
            }
        };
        text.ok_or_else(|| CoreError::not_found(messages::not_found()))
    }

    /// Turns the thread at a line into `todonotes` notes and, when the document the file is part of doesn't load
    /// `todonotes`, adds it where a build's fix adds a package. It is one change, with a version before it unless
    /// all of it is an edit of the shown document, which the editor undoes.
    pub fn comment_as_todo(
        &mut self,
        path: RelPath,
        line: u32,
        agent: bool,
        reply: Pending<TodoNotes>,
    ) {
        let path = path.0;
        // Refused before a version is taken, when it can't go ahead.
        let loading = match self.todonotes(&path, line, agent) {
            Ok(loading) => loading,
            Err(err) => return reply.send(Err(err)),
        };
        let spans = matches!(&loading, Loading::AddTo(file) if *file != path);
        let reason =
            (spans || self.docs.open.as_deref() != Some(&path)).then_some(Reason::CommentAsTodo);
        let turn: Then<TodoNotes> = Box::new(move |actor, snapshot| {
            let loading = actor.todonotes(&path, line, agent)?;
            let added_to = match &loading {
                Loading::AddTo(file) => Some(file.clone()),
                _ => None,
            };
            let (thread, preamble) = (path.clone(), added_to.clone());
            let chosen = move |rel: &str| rel == thread || Some(rel) == preamble.as_deref();
            let preamble = added_to.clone();
            let found = move |rel: &str, text: &str| -> Replacements {
                let mut places = Vec::new();
                if Some(rel) == preamble.as_deref() {
                    let place = Facts::read(text, FileKind::Tex).new_package;
                    let line = format!("\n\\usepackage{{{TODONOTES}}}");
                    places.extend(place.map(|place| (place, line)));
                }
                if rel == path {
                    places.extend(comments::todonotes(text, line));
                }
                places.sort_by_key(|(place, _)| *place);
                places
            };
            let edits = actor.edit_files(agent, chosen, found)?(actor, snapshot)?;
            Ok(TodoNotes {
                edits,
                added_to,
                needs_package: loading == Loading::NoPreamble,
            })
        });
        match agent {
            true => self.as_agent(Ok(turn), reply),
            false => self.before(reason, Ok(turn), reply),
        }
    }

    /// Whether the document `path` is part of loads `todonotes`, once `path` is seen to have a thread at `line`.
    fn todonotes(&mut self, path: &str, line: u32, agent: bool) -> Result<Loading, CoreError> {
        let text = self.thread_text(path, agent)?;
        if comments::todonotes(&text, line).is_none() {
            return Err(no_thread(path, line, &Text::new(&text)));
        }
        let facts = self.facts()?;
        let mut files: Vec<String> = self.tree.files.iter().cloned().collect();
        files.sort_unstable();
        let scan = Scan::new(facts, files, Arc::default());
        let loading = project::loading(&scan, self.tree.main.as_deref(), path, TODONOTES);
        if let (Loading::AddTo(file), true) = (&loading, agent) {
            self.agent_text(file)?;
        }
        Ok(loading)
    }
}

fn no_thread(path: &str, line: u32, text: &Text) -> CoreError {
    let refused = match line {
        1.. if line as usize <= text.lines.len() => messages::no_comment(path, line),
        _ => messages::no_line(path, line),
    };
    CoreError::not_found(refused)
}

/// Today's date where the computer is, as a comment writes it.
fn today() -> String {
    let (year, month, day, ..) =
        sys::local_time(SystemTime::now()).unwrap_or((1970, 1, 1, 0, 0, 0));
    format!("{year:04}-{month:02}-{day:02}")
}
