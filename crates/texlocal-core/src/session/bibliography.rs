//! A project's bibliography tidied, and another reference manager's library brought into it. Tidying only proposes:
//! each of its changes is made when it is asked for, as a change of its own.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::cite::{self, Library};
use texlocal_latex::syntax::SymbolKind;
use texlocal_latex::tidy::{self, Finding, Merge, TidyFix};
use texlocal_latex::{FileKind, file_kind, is_source, project};

use super::actor::Actor;
use super::edits::ProjectEdits;
use super::history::Then;
use super::scans::usages_in;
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

impl Actor {
    /// What tidying the bibliographies would change, as the editor has them.
    pub fn tidy_bibliography(&self, reply: Pending<Vec<Finding>>) {
        let bibs = self.bibliography_texts();
        let scan = self
            .tree
            .scan
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let cited = project::cited(&scan);
        reply.spawn(move || Ok(tidy::findings(&bibs, &cited)));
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
        let bibs = self.bibliography_texts();
        let file = tidy::mergeable(&bibs, &remove, &keep).map_err(CoreError::conflict)?;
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
        self.edit_files(agent, is_source, found)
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
        match self.library(&source, keyed, agent) {
            Ok((imported, None)) => reply.send(Ok(imported)),
            Ok(_) => {
                let add: Then<ImportedReferences> = Box::new(move |actor, snapshot| {
                    let (imported, add) = actor.library(&source, keyed, agent)?;
                    let edits = add.map(|add| add(actor, snapshot)).transpose()?;
                    Ok(ImportedReferences { edits, ..imported })
                });
                if agent {
                    self.as_agent(Ok(add), reply);
                } else {
                    self.before(Some(Reason::ImportReferences), Ok(add), reply);
                }
            }
            Err(err) => reply.send(Err(err)),
        }
    }

    /// What a library adds to the bibliography, and the edit that adds it when there's anything to add.
    fn library(
        &mut self,
        source: &str,
        keyed: bool,
        agent: bool,
    ) -> Result<(ImportedReferences, Option<Then<ProjectEdits>>), CoreError> {
        let taken = self.defined(SymbolKind::Citation)?;
        let bibs = self.bibliography_texts();
        let texts: Vec<&str> = bibs.iter().map(|(_, text)| text.as_str()).collect();
        let library = cite::library(source, keyed, &texts, taken)
            .map_err(|name| CoreError::conflict(messages::string_defined_otherwise(name)))?;
        let (file, add) = match library.added.is_empty() {
            true => (bibs.into_iter().next().map(|(file, _)| file), None),
            false => {
                let (file, add) = self.append_entries(&library.entries, agent)?;
                (Some(file), Some(add))
            }
        };
        let file = file.unwrap_or_default();
        Ok((
            ImportedReferences {
                file,
                library,
                edits: None,
            },
            add,
        ))
    }
}
