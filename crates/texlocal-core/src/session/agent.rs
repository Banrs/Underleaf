//! What an agent reads of an open project. These answer in lines counted from 1 and paths relative to the root,
//! with each message's English text, since an agent reads them rather than an app drawing them.

use std::sync::{Arc, PoisonError};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::is_text;
use texlocal_latex::project::{self, Indexed};
use texlocal_latex::syntax::SymbolKind;

use super::Pending;
use super::actor::Actor;
use super::watch::Tree;
use crate::settings::{self, ProjectSettings};
use crate::{CoreError, lf, lossy_string, messages, paths, projects};

/// The most of one file an agent reads, as for a search.
const READ_MAX: u64 = 8 << 20;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    name: String,
    root: String,
    settings: ProjectSettings,
    files: Vec<String>,
    // The PDF the last build made, as a full path.
    pdf: Option<String>,
    build: BuildSummary,
    // The files open in the editor, and whether each has edits not yet saved.
    documents: Vec<OpenDocument>,
    // The file shown in the editor and the line its caret is on.
    shown: Option<ShownFile>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildSummary {
    pub compiling: bool,
    // Whether the sources changed after the last build began.
    pub outdated: bool,
    pub last: Option<LastBuild>,
}

#[derive(Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LastBuild {
    pub ok: bool,
    pub stopped: bool,
    pub duration_ms: u64,
    pub errors: usize,
    pub warnings: usize,
    pub bad_boxes: usize,
}

#[derive(Serialize, JsonSchema)]
struct OpenDocument {
    path: String,
    unsaved: bool,
}

#[derive(Serialize, JsonSchema)]
struct ShownFile {
    path: String,
    line: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileText {
    path: String,
    // How many lines the whole file has.
    lines: u32,
    from: u32,
    to: u32,
    text: String,
    // Whether the text holds edits the editor hasn't saved yet.
    unsaved: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentIssues {
    pub build: BuildSummary,
    pub issues: Vec<AgentIssue>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentIssue {
    pub kind: AgentIssueKind,
    // A build's log, or the project's own checks, which run as the sources change.
    pub from: AgentIssueFrom,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AgentIssueKind {
    Error,
    Warning,
    BadBox,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AgentIssueFrom {
    Build,
    Check,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct HeadingList {
    // The words of the document the main file makes.
    words: usize,
    headings: Vec<HeadingAt>,
}

#[derive(Serialize, JsonSchema)]
struct HeadingAt {
    // 0 for a part, 1 for a chapter, down to 5 for a paragraph.
    depth: usize,
    level: &'static str,
    title: String,
    file: String,
    line: usize,
}

impl Actor {
    pub fn summary(&self) -> Summary {
        let mut files: Vec<String> = self.tree.files.iter().cloned().collect();
        files.sort_unstable();
        let dirty = self.docs.dirty_paths();
        let documents = self.docs.keys().map(|path| OpenDocument {
            unsaved: dirty.contains(path),
            path: path.clone(),
        });
        let shown = self.docs.open.clone().map(|path| {
            let caret = self.docs.caret.as_ref().filter(|(at, _)| *at == path);
            let line = caret.and_then(|(_, offset)| {
                let doc = self.docs.get(&path)?;
                Some(doc.doc.with(|source| source.line_at(*offset as u32)))
            });
            ShownFile { path, line }
        });
        Summary {
            name: self.core.project.name(),
            root: self.core.project.root.to_string_lossy().into_owned(),
            settings: settings::shown(&self.core.project, self.tree.main.clone()),
            files,
            pdf: self.core.pdf.built.clone(),
            build: self.builds.summary(),
            documents: documents.collect(),
            shown,
        }
    }

    pub fn read_text(
        &self,
        path: String,
        from: Option<u32>,
        to: Option<u32>,
        reply: Pending<FileText>,
    ) {
        if !is_text(&path) {
            return reply.send(Err(CoreError::bad_request(messages::not_text(&path))));
        }
        let unsaved = self.docs.dirty_paths().contains(&path);
        let (root, docs) = (self.core.project.root.clone(), self.docs.handles());
        // A document the editor hasn't yet taken the disk's text into is read from disk.
        let in_editor = !self.docs.reloading(&path);
        reply.spawn(move || {
            let text = match docs.get(&path).filter(|_| in_editor) {
                Some(doc) => doc.snapshot().0,
                None => {
                    let abs = paths::safe_path(&root, &path)?;
                    // A link may lead out of the project, where an agent may not have been let read.
                    if let (Ok(real), Ok(real_root)) = (abs.canonicalize(), root.canonicalize())
                        && !real.starts_with(&real_root)
                    {
                        return Err(CoreError::bad_request(messages::path_escapes()));
                    }
                    let bytes = projects::read_capped(&abs, READ_MAX)?;
                    let bytes = match bytes {
                        Some(bytes) => bytes,
                        None if abs.is_file() => {
                            return Err(CoreError::bad_request(messages::too_large(&path)));
                        }
                        None => return Err(CoreError::not_found(messages::not_found())),
                    };
                    lf(lossy_string(bytes))
                }
            };
            Ok(lines_of(path, &text, from, to, unsaved))
        });
    }

    pub fn build_and_wait(&mut self, reply: Pending<AgentIssues>) {
        if let Err(err) = self.compile(false) {
            return reply.send(Err(err));
        }
        if self.builds.busy() {
            self.builds.waiting.push(reply);
        } else {
            reply.send(Err(CoreError::conflict(messages::build_not_saved())));
        }
    }

    pub fn answer_build_waiters(&mut self) {
        if self.builds.busy() {
            return;
        }
        for reply in std::mem::take(&mut self.builds.waiting) {
            reply.send(Ok(self.builds.issues()));
        }
    }
}

impl Tree {
    pub fn indexed(&self, kind: SymbolKind, name: Option<String>, reply: Pending<Vec<Indexed>>) {
        let scan = Arc::clone(&self.scan.read().unwrap_or_else(PoisonError::into_inner));
        reply.spawn(move || {
            let mut indexed = project::index(&scan, kind);
            if let Some(name) = name {
                indexed.retain(|indexed| indexed.name == name);
            }
            Ok(indexed)
        });
    }

    pub fn headings(&self, reply: Pending<HeadingList>) {
        let scan = Arc::clone(&self.scan.read().unwrap_or_else(PoisonError::into_inner));
        let main = self.main.clone();
        reply.spawn(move || {
            let analysis = project::analyze(&scan, main.as_deref(), None);
            let headings = analysis.outline.iter().map(|heading| HeadingAt {
                depth: heading.depth(),
                level: heading.level,
                title: heading.title.clone(),
                file: heading.file.clone(),
                line: heading.line,
            });
            Ok(HeadingList {
                words: analysis.words(),
                headings: headings.collect(),
            })
        });
    }
}

fn lines_of(
    path: String,
    text: &str,
    from: Option<u32>,
    to: Option<u32>,
    unsaved: bool,
) -> FileText {
    let all: Vec<&str> = text.split_inclusive('\n').collect();
    let lines = all.len() as u32;
    let from = from.unwrap_or(1).clamp(1, lines.max(1));
    let to = to.unwrap_or(lines).clamp(from - 1, lines);
    let text = all[(from - 1) as usize..to as usize].concat();
    FileText {
        path,
        lines,
        from,
        to,
        text,
        unsaved,
    }
}

#[cfg(test)]
mod tests {
    use super::lines_of;

    #[test]
    fn a_range_of_lines_is_cut_from_the_text_and_clamped_to_it() {
        let text = "one\ntwo\nthree\n";
        let read = |from, to| {
            let read = lines_of("a.tex".into(), text, from, to, false);
            (read.from, read.to, read.lines, read.text)
        };
        assert_eq!(read(None, None), (1, 3, 3, text.to_owned()));
        assert_eq!(read(Some(2), Some(2)), (2, 2, 3, "two\n".to_owned()));
        assert_eq!(read(Some(3), Some(9)), (3, 3, 3, "three\n".to_owned()));
        assert_eq!(read(Some(9), None), (3, 3, 3, "three\n".to_owned()));
        assert_eq!(read(Some(2), Some(1)), (2, 1, 3, String::new()));
        let empty = lines_of("e.tex".into(), "", None, None, false);
        assert_eq!((empty.from, empty.to, empty.lines), (1, 0, 0));
    }
}
