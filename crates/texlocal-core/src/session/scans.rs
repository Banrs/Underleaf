use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::facts::{Facts, Place};
use texlocal_latex::project::Scan;
use texlocal_latex::search::Query;
use texlocal_latex::syntax::{self, SymbolKind};
use texlocal_latex::{file_kind, is_source, is_text};

use super::actor::Actor;
use super::{Document, Pending};
use crate::projects::{self, SearchGroup};
use crate::{CoreError, file_text, paths};

/// The most matches a project search gives.
pub const SEARCH_MAX: usize = 100;

#[derive(Serialize, JsonSchema)]
pub(crate) struct Usages {
    name: String,
    groups: Vec<SearchGroup>,
}

impl Actor {
    /// The open documents, but for those the editor hasn't yet taken the disk's text into: the disk's is the newer.
    pub(super) fn settled_docs(&self) -> HashMap<String, Document> {
        let mut docs = self.docs.handles();
        docs.retain(|path, _| !self.docs.reloading(path));
        docs
    }

    /// The project's sources read now, `docs` as the editor has them, for a request that can't wait on the outline's scan.
    pub(super) fn source_scan(&self, docs: &HashMap<String, Document>) -> Result<Scan, CoreError> {
        let read = projects::scan_facts(&self.core.project, &self.tree.facts, &texts(docs))?;
        let files = read.keys().cloned().collect();
        Ok(Scan::new(read, files, Arc::default()))
    }

    pub fn search(&self, query: Query, agent: bool, reply: Pending<Vec<SearchGroup>>) {
        let (project, docs) = (self.core.project.clone(), self.docs.handles());
        reply.spawn(move || {
            let found = |_: &str, text: &str| query.places(text);
            let open = texts(&docs);
            // An agent reads nothing through a link that leads out of the project, as `agent_path` has it.
            let root = project.root.canonicalize()?;
            let within = |rel: &str| !agent || projects::inside(&root, &project.root.join(rel));
            let chosen = |rel: &str| is_text(rel) && within(rel);
            projects::search_project(&project, &open, &chosen, &found, SEARCH_MAX)
        });
    }

    pub fn usages(&self, path: &str, offset: u32, reply: Pending<Option<Usages>>) {
        let Some(doc) = self.docs.get(path).map(|doc| doc.doc.clone()) else {
            return reply.send(Ok(None));
        };
        let (project, docs) = (self.core.project.clone(), self.docs.handles());
        reply.spawn(move || {
            let symbol = doc.with(|source| source.symbol_at(offset));
            let named = symbol.and_then(|found| match found.kind {
                SymbolKind::File => Some((SymbolKind::File, found.file?)),
                kind => Some((kind, found.name)),
            });
            let Some((kind, name)) = named else {
                return Ok(None);
            };
            let symbols = doc.symbols();
            let found = |rel: &str, text: &str| {
                usages_in(rel, text, kind, &name, |file| symbols.spelt(file))
            };
            let groups =
                projects::search_project(&project, &texts(&docs), &is_source, &found, usize::MAX);
            let name = match kind {
                SymbolKind::Label => format!("\\label{{{name}}}"),
                SymbolKind::Citation => format!("\\cite{{{name}}}"),
                SymbolKind::Environment => format!("\\begin{{{name}}}"),
                _ => name,
            };
            groups.map(|groups| Some(Usages { name, groups }))
        });
    }
}

/// Where a file's text uses the symbol. A label or citation is spelt out where it's used, so a text without its name
/// isn't parsed.
pub(super) fn usages_in(
    rel: &str,
    text: &str,
    kind: SymbolKind,
    name: &str,
    spelt: impl Fn(&str) -> Option<String>,
) -> Vec<Place> {
    if matches!(kind, SymbolKind::Label | SymbolKind::Citation) && !text.contains(name) {
        return Vec::new();
    }
    syntax::usages(&Facts::read(text, file_kind(rel)), rel, kind, name, spelt)
}

pub(super) fn texts(docs: &HashMap<String, Document>) -> HashMap<String, String> {
    let texts = docs
        .iter()
        .map(|(path, doc)| (path.clone(), doc.snapshot().0));
    texts.collect()
}

/// A file's text as the session sees it: the open document's, else the file on disk with its line endings made LF.
pub(super) fn current_text(
    docs: &HashMap<String, Document>,
    root: &Path,
    rel: &str,
) -> Option<String> {
    match docs.get(rel) {
        Some(doc) => Some(doc.snapshot().0),
        None => fs::read(paths::safe_path(root, rel).ok()?)
            .ok()
            .map(file_text),
    }
}
