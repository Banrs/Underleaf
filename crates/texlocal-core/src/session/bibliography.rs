//! A project's bibliography tidied, and another reference manager's library brought into it. Tidying only proposes:
//! each of its changes is made when it is asked for, as a change of its own.

use std::path::PathBuf;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::cite::{self, Library};
use texlocal_latex::facts::Place;
use texlocal_latex::syntax::SymbolKind;
use texlocal_latex::tidy::{self, Finding, Merge, TidyFix};
use texlocal_latex::{FileKind, file_kind, is_source, project, utf16};

use super::actor::Actor;
use super::edits::ProjectEdits;
use super::history::Then;
use super::scans::{current_text, usages_in};
use super::{Msg, Pending};
use crate::projects::Reason;
use crate::{CoreError, convert, messages};

#[derive(Serialize, JsonSchema)]
pub(crate) struct ImportedReferences {
    // The bibliography they are added to.
    pub file: String,
    #[serde(flatten)]
    pub library: Library,
    // None when nothing was added.
    pub edits: Option<ProjectEdits>,
}

pub(super) struct Bibliography {
    pub files: Vec<(String, String)>,
    scan: project::Scan,
}

impl Bibliography {
    pub fn target(&self) -> String {
        self.files
            .first()
            .map_or_else(|| "references.bib".into(), |(name, _)| name.clone())
    }

    pub fn taken(&self, key: &str) -> bool {
        self.scan
            .facts
            .values()
            .flat_map(|facts| &facts.defined.citations)
            .any(|entry| entry.name.eq_ignore_ascii_case(key))
    }

    fn merge_file(&self, remove: &str, keep: &str) -> Result<String, CoreError> {
        tidy::mergeable(&self.files, remove, keep).map_err(CoreError::conflict)
    }
}

impl Actor {
    /// Resolve names and citations against the same sources, even during the outline debounce.
    pub(super) fn bibliography(&self) -> Result<Bibliography, CoreError> {
        let docs = self.settled_docs();
        let scan = self.source_scan(&docs)?;
        let mut paths = self
            .tree
            .main
            .as_deref()
            .map_or_else(Vec::new, |main| project::bibliographies(&scan, main));
        if paths.is_empty() {
            paths.extend(
                scan.facts
                    .keys()
                    .find(|file| file_kind(file) == FileKind::Bib)
                    .cloned(),
            );
        }
        let mut files = Vec::new();
        for path in paths {
            let text = current_text(&docs, &self.core.project.root, &path)
                .ok_or_else(|| CoreError::conflict(messages::changed_on_disk(&path)))?;
            files.push((path, text));
        }
        Ok(Bibliography { files, scan })
    }

    pub fn tidy_bibliography(&self, reply: Pending<Vec<Finding>>) {
        let read = self.bibliography();
        reply.spawn(move || {
            let bibs = read?;
            Ok(tidy::findings(&bibs.files, &project::cited(&bibs.scan)))
        });
    }

    /// Makes a change tidying proposed, if the bibliographies still call for it. A merge takes the entry out and cites
    /// the one kept wherever it was cited.
    pub fn tidy_fix(&mut self, fix: TidyFix, agent: bool) -> Result<Then<ProjectEdits>, CoreError> {
        let Merge { remove, keep } = match fix {
            TidyFix::Merge(merge) => merge,
            TidyFix::Rename(rename) => {
                return self.rename_symbol(SymbolKind::Citation, rename.from, rename.to, agent);
            }
        };
        self.text_to_edit()?;
        let file = self.bibliography()?.merge_file(&remove, &keep)?;
        Ok(Box::new(move |actor, snapshot| {
            let bibs = actor.bibliography()?;
            if bibs.merge_file(&remove, &keep)? != file {
                return Err(CoreError::conflict(messages::changed_on_disk(&file)));
            }
            let selected = move |rel: &str| {
                is_source(rel)
                    && (file_kind(rel) != FileKind::Bib
                        || bibs.files.iter().any(|(path, _)| path == rel))
            };
            let found = move |rel: &str, text: &str| match file_kind(rel) {
                FileKind::Bib => tidy::merged(text, &remove, &keep, rel == file),
                _ => {
                    let cited = usages_in(rel, text, SymbolKind::Citation, &remove, |_| None);
                    cited
                        .into_iter()
                        .map(|place| (place, keep.clone()))
                        .collect()
                }
            };
            actor.edit_files(agent, selected, found)?(actor, snapshot)
        }))
    }

    /// Adds the references of another reference manager's library that the bibliography hasn't yet, read off the
    /// actor.
    pub fn import_references(
        &mut self,
        path: PathBuf,
        agent: bool,
        reply: Pending<ImportedReferences>,
    ) {
        let (service, owner, tx) = (
            Arc::clone(&self.core.service),
            self.core.children,
            self.core.tx.clone(),
        );
        tokio::spawn(async move {
            match convert::library(&service, owner, &path).await {
                Ok((library, keyed)) => {
                    let add = move |actor: &mut Actor| {
                        if actor.closing() {
                            return reply.send(Err(super::gone()));
                        }
                        actor.add_library(library, keyed, agent, reply);
                    };
                    let _ = tx.send(Msg::Snapshotted(Box::new(add)));
                }
                Err(err) => reply.send(Err(err)),
            }
        });
    }

    /// Adds a library's entries with a version before, unless the bibliography has them all.
    fn add_library(
        &mut self,
        source: String,
        keyed: bool,
        agent: bool,
        reply: Pending<ImportedReferences>,
    ) {
        self.add_entries(
            agent,
            Reason::ImportReferences,
            reply,
            move |bibs| {
                let texts: Vec<_> = bibs.files.iter().map(|(_, text)| text.as_str()).collect();
                let mut library = cite::library(&source, keyed, &texts, |key| bibs.taken(key))
                    .map_err(|name| {
                        CoreError::conflict(messages::string_defined_otherwise(name))
                    })?;
                let entries = if library.added.is_empty() {
                    String::new()
                } else {
                    std::mem::take(&mut library.entries)
                };
                Ok((
                    ImportedReferences {
                        file: bibs.target(),
                        library,
                        edits: None,
                    },
                    entries,
                ))
            },
            |answer, edits| answer.edits = Some(edits),
        );
    }

    /// A single fetched citation and an imported library follow the same rules. Skip a version for
    /// duplicates and resolve keys again after History finishes, in case the bibliography changed.
    pub(super) fn add_entries<T: Serialize + 'static>(
        &mut self,
        agent: bool,
        reason: Reason,
        reply: Pending<T>,
        prepare: impl Fn(&Bibliography) -> Result<(T, String), CoreError> + Send + 'static,
        attach: fn(&mut T, ProjectEdits),
    ) {
        let plan = self
            .text_to_edit()
            .and_then(|_| prepare(&self.bibliography()?));
        match plan {
            Err(err) => return reply.send(Err(err)),
            Ok((answer, entries)) if entries.is_empty() => return reply.send(Ok(answer)),
            _ => {}
        }
        let append: Then<T> = Box::new(move |actor, snapshot| {
            let bibs = actor.bibliography()?;
            let (mut answer, entries) = prepare(&bibs)?;
            if !entries.is_empty() {
                let file = bibs.target();
                if bibs.files.is_empty() {
                    actor.create_entry("", &file, false)?;
                }
                let found = move |_: &str, text: &str| {
                    let gap = if text.is_empty() || text.ends_with("\n\n") {
                        ""
                    } else if text.ends_with('\n') {
                        "\n"
                    } else {
                        "\n\n"
                    };
                    let place = Place {
                        line: text.bytes().filter(|&b| b == b'\n').count() as u32 + 1,
                        column: utf16::len(text.rsplit('\n').next().unwrap_or_default()) as u32,
                        length: 0,
                    };
                    vec![(place, format!("{gap}{entries}"))]
                };
                let add = actor.edit_files(agent, move |rel| rel == file, found)?;
                attach(&mut answer, add(actor, snapshot)?);
            }
            Ok(answer)
        });
        if agent {
            self.as_agent(Ok(append), reply);
        } else {
            self.before(Some(reason), Ok(append), reply);
        }
    }
}
