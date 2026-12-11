//! What an agent reads of an open project. These answer in lines counted from 1 and paths relative to the root,
//! with each message's English text, since an agent reads them rather than an app drawing them.

use std::path::Path;
use std::sync::{Arc, PoisonError};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::logparse::Fix;
use texlocal_latex::project::{self, Indexed, Limit};
use texlocal_latex::syntax::SymbolKind;
use texlocal_latex::{is_text, utf16};

use super::actor::Actor;
use super::navigate::QuickHelp;
use super::watch::Tree;
use super::{Document, Pending};
use crate::pageimage::{self, Region, RenderedPage};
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
    // The words of the document the main file makes, as the outline counts them, once the project's files are read.
    words: Option<usize>,
    // The project's word limit beside `words`.
    word_limit: Option<Limit>,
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
    // The pages of the PDF the last build made, as the engine's log counts them.
    pub pages: Option<u32>,
    // The project's page limit beside `pages`, when a limit is set and the pages are known.
    pub page_limit: Option<Limit>,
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
    // What TeXLocal offers to fix it with.
    pub fix: Option<AgentFix>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentFix {
    // What `AgentApplyFix` takes.
    pub id: String,
    pub title: String,
    // Whether an agent may apply it: shell escape is the person's to turn on.
    pub for_agents: bool,
}

impl From<&Fix> for AgentFix {
    fn from(fix: &Fix) -> Self {
        Self {
            id: fix.id(),
            title: fix.title().text,
            for_agents: *fix != Fix::ShellEscape,
        }
    }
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
#[serde(rename_all = "camelCase")]
pub(crate) struct HeadingList {
    // The words of the document the main file makes.
    words: usize,
    // The project's word limit beside `words`.
    word_limit: Option<Limit>,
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
        let scan = Arc::clone(
            &self
                .tree
                .scan
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let main = self.tree.main.as_deref();
        let words = main
            .filter(|main| scan.facts.contains_key(*main))
            .map(|main| project::words(&scan, main));
        let limit = self.core.limits.words;
        Summary {
            name: self.core.project.name(),
            root: self.core.project.root.to_string_lossy().into_owned(),
            settings: settings::shown(&self.core.project, self.tree.main.clone()),
            files,
            words,
            word_limit: words.and_then(|words| Some(Limit::of(limit?, words))),
            pdf: self.core.pdf.built.clone(),
            build: self.builds.summary(&self.core),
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
                None => read_from_disk(&root, &path)?,
            };
            Ok(lines_of(path, &text, from, to, unsaved))
        });
    }

    /// Quick help for what is at a line and column of a file, as the editor has it or else as the disk has it.
    pub fn agent_look_up(
        &self,
        path: String,
        line: u32,
        column: u32,
        reply: Pending<Option<QuickHelp>>,
    ) {
        if !is_text(&path) {
            return reply.send(Err(CoreError::bad_request(messages::not_text(&path))));
        }
        let open = self.docs.get(&path).filter(|_| !self.docs.reloading(&path));
        let doc = match open {
            Some(open) => open.doc.clone(),
            None => match read_from_disk(&self.core.project.root, &path) {
                Ok(text) => {
                    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
                    let scan = Arc::clone(&self.tree.scan);
                    Document::new(0, &path, &text, tx, scan)
                }
                Err(err) => return reply.send(Err(err)),
            },
        };
        let text = doc.snapshot().0;
        let Some(offset) = utf16_offset(&text, line, column) else {
            let refused = messages::no_place(line, column);
            return reply.send(Err(CoreError::bad_request(refused)));
        };
        self.help_at(doc, offset, reply);
    }

    /// Renders a page of the last build's PDF, or a region of it.
    pub fn page_image(
        &self,
        page: u32,
        region: Option<Region>,
        scale: Option<f64>,
        reply: Pending<RenderedPage>,
    ) {
        let Some(pdf) = self.core.pdf.built.clone() else {
            return reply.send(Err(CoreError::not_found(messages::no_pdf_yet())));
        };
        let (service, owner) = (Arc::clone(&self.core.service), self.core.children);
        tokio::spawn(async move {
            let rendered = pageimage::render(service, owner, pdf.into(), page, region, scale);
            reply.send(rendered.await);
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
            reply.send(Ok(self.builds.issues(&self.core)));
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

    pub fn headings(&self, word_limit: Option<u32>, reply: Pending<HeadingList>) {
        let scan = Arc::clone(&self.scan.read().unwrap_or_else(PoisonError::into_inner));
        let main = self.main.clone();
        reply.spawn(move || {
            let analysis = project::analyze(&scan, main.as_deref(), None).against(word_limit);
            let headings = analysis.outline.iter().map(|heading| HeadingAt {
                depth: heading.depth(),
                level: heading.level,
                title: heading.title.clone(),
                file: heading.file.clone(),
                line: heading.line,
            });
            Ok(HeadingList {
                words: analysis.words(),
                word_limit: analysis.word_limit(),
                headings: headings.collect(),
            })
        });
    }
}

/// A text file's text on disk, unless a link leads it out of the project, where an agent may not have been let read.
fn read_from_disk(root: &Path, path: &str) -> Result<String, CoreError> {
    let abs = paths::safe_path(root, path)?;
    if let (Ok(real), Ok(real_root)) = (abs.canonicalize(), root.canonicalize())
        && !real.starts_with(&real_root)
    {
        return Err(CoreError::bad_request(messages::path_escapes()));
    }
    match projects::read_capped(&abs, READ_MAX)? {
        Some(bytes) => Ok(lf(lossy_string(bytes))),
        None if abs.is_file() => Err(CoreError::bad_request(messages::too_large(path))),
        None => Err(CoreError::not_found(messages::not_found())),
    }
}

/// The UTF-16 offset of a line and column, both from 1, the column in characters. A column just past the line's end
/// is its end.
fn utf16_offset(text: &str, line: u32, column: u32) -> Option<u32> {
    let (line, column) = (
        line.checked_sub(1)? as usize,
        column.checked_sub(1)? as usize,
    );
    let start = match line {
        0 => 0,
        _ => text.match_indices('\n').nth(line - 1)?.0 + 1,
    };
    let rest = &text[start..];
    let this = &rest[..rest.find('\n').unwrap_or(rest.len())];
    let before: String = this.chars().take(column).collect();
    if before.chars().count() < column {
        return None;
    }
    Some((utf16::len(&text[..start]) + utf16::len(&before)) as u32)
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
    use super::{lines_of, utf16_offset};

    #[test]
    fn a_line_and_column_in_characters_is_a_utf16_offset() {
        let text = "ab\né😀x\n\nend";
        assert_eq!(utf16_offset(text, 1, 1), Some(0));
        assert_eq!(utf16_offset(text, 1, 3), Some(2));
        assert_eq!(utf16_offset(text, 1, 4), None);
        assert_eq!(utf16_offset(text, 2, 3), Some(3 + 1 + 2));
        assert_eq!(utf16_offset(text, 3, 1), Some(8));
        assert_eq!(utf16_offset(text, 4, 2), Some(10));
        assert_eq!(utf16_offset(text, 5, 1), None);
        assert_eq!(utf16_offset(text, 0, 1), None);
    }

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
