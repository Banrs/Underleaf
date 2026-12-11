use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError};

use schemars::JsonSchema;
use serde::Serialize;

use texlocal_latex::cite::PdfReference;
use texlocal_latex::facts::{Facts, Place};
use texlocal_latex::logparse::Fix;
use texlocal_latex::lookup::Candidate;
use texlocal_latex::message::Message;
use texlocal_latex::search::Query;
use texlocal_latex::syntax::{self, SymbolKind, Text, TextEdit};
use texlocal_latex::{FileKind, cite, file_kind, project, utf16};

use super::actor::Actor;
use super::documents::Doc;
use super::history::Then;
use super::scans::{current_text, usages_in};
use super::{Msg, Pending};
use crate::messages;
use crate::projects::{self, Reason, Replacements, Written};
use crate::settings::{Engine, SettingsPatch};
use crate::{CoreError, citations, packages, paths};

type Said = fn(&str) -> Message;

#[derive(Default, Serialize, JsonSchema)]
pub(crate) struct ProjectEdits {
    pub edits: Option<DocumentEdits>,
    pub written: Vec<Written>,
    pub snapshot: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct DocumentEdits {
    pub path: String,
    pub version: u64,
    pub edits: Vec<TextEdit>,
    // Set on a reload of an agent's change, which the editor's undo names so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<bool>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Fixed {
    edits: Option<DocumentEdits>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct AddedCitation {
    pub key: String,
    pub file: String,
    // None when the bibliography had the entry already.
    pub edits: Option<ProjectEdits>,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FoundReference {
    #[serde(flatten)]
    pub reference: Candidate,
    // The key the project's bibliography has it under already.
    pub in_bibliography: Option<String>,
}

/// A fetched citation: the entry a bibliography has already, or the edit that adds it.
enum Citation {
    Had(AddedCitation),
    Add(Then<AddedCitation>),
}

impl Actor {
    pub fn replace(
        &mut self,
        query: Query,
        to: String,
        agent: bool,
    ) -> Result<Then<ProjectEdits>, CoreError> {
        let found = move |_: &str, text: &str| query.places(text);
        self.edit_project(agent, texlocal_latex::is_text, found, to)
    }

    pub fn rename_symbol(
        &mut self,
        kind: SymbolKind,
        from: String,
        to: String,
        agent: bool,
    ) -> Result<Then<ProjectEdits>, CoreError> {
        let (bad_name, undefined, exists): (fn() -> Message, Said, Said) = match kind {
            SymbolKind::Label => (
                messages::bad_label_name,
                |name| texlocal_latex::messages::no_label(name),
                |name| messages::label_exists(name),
            ),
            SymbolKind::Citation => (
                messages::bad_citation_name,
                |name| texlocal_latex::messages::no_citation(name),
                |name| messages::citation_exists(name),
            ),
            _ => return Err(CoreError::bad_request(messages::renamed_symbol_unfit())),
        };
        if to.is_empty() || to.contains(|c: char| "{}%\\,".contains(c) || c.is_whitespace()) {
            return Err(CoreError::bad_request(bad_name()));
        }
        let defines = self.defined(kind)?;
        if !defines(&from) {
            return Err(CoreError::not_found(undefined(&from)));
        }
        if defines(&to) {
            return Err(CoreError::conflict(exists(&to)));
        }
        let found = move |rel: &str, text: &str| usages_in(rel, text, kind, &from, |_| None);
        self.edit_project(agent, texlocal_latex::is_source, found, to)
    }

    pub fn fix(&mut self, fix: Fix, reply: Pending<Option<Fixed>>) {
        let patch = match fix {
            Fix::Install(file) => {
                let (service, children) = (Arc::clone(&self.core.service), self.core.children);
                tokio::spawn(async move {
                    let path = service.tool_paths().0;
                    let installed =
                        packages::install_package(&service.processes, children, &file, &path).await;
                    reply.send(match installed {
                        Err(err) if err.kind == crate::ErrorKind::Denied => Ok(None),
                        installed => installed.map(|_| Some(Fixed { edits: None })),
                    });
                });
                return;
            }
            Fix::AddPackage(name) => {
                let added = self
                    .add_package(name, false)
                    .map(|add| -> Then<Option<Fixed>> {
                        Box::new(|actor, snapshot| {
                            add(actor, snapshot).map(|added| Some(Fixed { edits: added.edits }))
                        })
                    });
                return self.before(Some(Reason::AddPackage), added, reply);
            }
            Fix::Xelatex => SettingsPatch {
                engine: Some(Engine::Xelatex),
                ..SettingsPatch::default()
            },
            Fix::ShellEscape => SettingsPatch {
                shell_escape: Some(true),
                ..SettingsPatch::default()
            },
        };
        reply.send(
            self.set_settings(&patch, false)
                .map(|()| Some(Fixed { edits: None })),
        );
    }

    pub(super) fn add_package(
        &mut self,
        name: String,
        agent: bool,
    ) -> Result<Then<ProjectEdits>, CoreError> {
        let main = self.tree.main.clone();
        let line = format!("\n\\usepackage{{{name}}}");
        let found = move |_: &str, text: &str| {
            let facts = Facts::read(text, FileKind::Tex);
            let loaded = facts.packages.contains(&name);
            facts.new_package.filter(|_| !loaded).into_iter().collect()
        };
        let main = move |rel: &str| Some(rel) == main.as_deref();
        self.edit_project(agent, main, found, line)
    }

    /// Adds fetched BibTeX to the bibliography the main file names, else the project's first `.bib`, else a new
    /// `references.bib`, unless one of them has an entry with its DOI or arXiv identifier already. `keyed` keeps the
    /// entry's own key.
    pub fn add_citation(
        &mut self,
        fetched: String,
        keyed: bool,
        agent: bool,
        reply: Pending<AddedCitation>,
    ) {
        match self.citation(&fetched, keyed, agent) {
            Ok(Citation::Had(found)) => reply.send(Ok(found)),
            Ok(Citation::Add(_)) => self.before(
                Some(Reason::AddCitation),
                Ok(Box::new(move |actor, snapshot| {
                    match actor.citation(&fetched, keyed, agent)? {
                        Citation::Had(found) => Ok(found),
                        Citation::Add(then) => then(actor, snapshot),
                    }
                })),
                reply,
            ),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// Fetches the BibTeX for a DOI, an arXiv identifier or an item of Zotero's, off the actor, then adds it as
    /// `add_citation` does.
    pub fn add_reference(&mut self, id: String, agent: bool, reply: Pending<AddedCitation>) {
        let (service, children) = (Arc::clone(&self.core.service), self.core.children);
        let tx = self.core.tx.clone();
        tokio::spawn(async move {
            match citations::fetch(&service, children, &id).await {
                Ok((fetched, keyed)) => {
                    let add = move |actor: &mut Actor| {
                        if actor.closing() {
                            return reply.send(Err(super::gone()));
                        }
                        actor.add_citation(fetched, keyed, agent, reply);
                    };
                    let _ = tx.send(Msg::Snapshotted(Box::new(add)));
                }
                Err(err) => reply.send(Err(err)),
            }
        });
    }

    /// The facts of each of the project's sources, as the open document has its own now.
    pub(super) fn facts(&mut self) -> Result<BTreeMap<String, Arc<Facts>>, CoreError> {
        let open = self.text_to_edit()?;
        let texts = open.map(|open| (open.path, open.text));
        projects::scan_facts(
            &self.core.project,
            &self.tree.facts,
            &texts.into_iter().collect(),
        )
    }

    fn defined(&mut self, kind: SymbolKind) -> Result<impl Fn(&str) -> bool + use<>, CoreError> {
        let read = self.facts()?;
        Ok(move |name: &str| {
            let mut files = read.values();
            files.any(|facts| !syntax::definitions(&facts.defined, kind, name).is_empty())
        })
    }

    /// Whether the project has an entry under a key, in any case: BibTeX reads `Smith2000` and `smith2000` as one key.
    pub(super) fn key_taken(&mut self) -> Result<impl Fn(&str) -> bool + use<>, CoreError> {
        let read = self.facts()?;
        Ok(move |key: &str| {
            let mut keys = read.values().flat_map(|facts| &facts.defined.citations);
            keys.any(|defined| defined.name.eq_ignore_ascii_case(key))
        })
    }

    fn citation(&mut self, fetched: &str, keyed: bool, agent: bool) -> Result<Citation, CoreError> {
        let taken = self.key_taken()?;
        let tidied = cite::tidy(fetched, keyed, taken)
            .ok_or_else(|| CoreError::bad_request(messages::no_bibtex()))?;
        let (doi, eprint) = (tidied.doi.as_deref(), tidied.eprint.as_deref());
        for (bib, text) in self.bibliography_texts() {
            let had = match doi.or(eprint) {
                Some(_) => cite::find_entry(&text, doi, eprint),
                None => cite::find_work(&text, &tidied.entry),
            };
            if let Some(key) = had {
                return Ok(Citation::Had(AddedCitation {
                    key,
                    file: bib,
                    edits: None,
                }));
            }
        }
        let (file, add) = self.append_entries(&tidied.entry, agent)?;
        let key = tidied.key;
        Ok(Citation::Add(Box::new(move |actor, snapshot| {
            add(actor, snapshot).map(|edits| AddedCitation {
                key,
                file,
                edits: Some(edits),
            })
        })))
    }

    /// Adds BibTeX entries at the end of the bibliography the main file names first, else the project's first `.bib`,
    /// else a new `references.bib`. Gives the file, and the edit.
    pub(super) fn append_entries(
        &mut self,
        entries: &str,
        agent: bool,
    ) -> Result<(String, Then<ProjectEdits>), CoreError> {
        let bibs = self.bibliographies();
        let new = bibs.is_empty();
        let file = bibs
            .into_iter()
            .next()
            .unwrap_or_else(|| "references.bib".to_owned());
        let (root, docs) = (&self.core.project.root, self.docs.handles());
        let before = current_text(&docs, root, &file).unwrap_or_default();
        let gap = match () {
            () if before.is_empty() || before.ends_with("\n\n") => "",
            () if before.ends_with('\n') => "\n",
            () => "\n\n",
        };
        let target = file.clone();
        let end = |_: &str, text: &str| {
            let lines = Text::new(text).lines;
            let start = lines.last().copied().unwrap_or_default();
            let column = utf16::len(text) as u32 - start;
            vec![Place {
                line: lines.len() as u32,
                column,
                length: 0,
            }]
        };
        let add = self.edit_project(
            agent,
            move |rel| rel == target,
            end,
            format!("{gap}{entries}"),
        )?;
        let made = file.clone();
        // Made only once the version before is taken and the edit goes ahead.
        let add: Then<ProjectEdits> = Box::new(move |actor, snapshot| {
            let root = &actor.core.project.root;
            if new && paths::safe_path(root, &made).is_ok_and(|path| !path.exists()) {
                actor.create_entry("", &made, false)?;
            }
            add(actor, snapshot)
        });
        Ok((file, add))
    }

    /// Finds references by words, in Crossref and PubMed or in Zotero, off the actor, marking those the bibliography
    /// has already.
    pub fn find_references(
        &self,
        query: String,
        zotero: bool,
        reply: Pending<Vec<FoundReference>>,
    ) {
        let bibs = self.bibliography_texts().into_iter();
        let bibs: Vec<String> = bibs.map(|(_, text)| text).collect();
        let (service, children) = (Arc::clone(&self.core.service), self.core.children);
        tokio::spawn(async move {
            let path = service.tool_paths().0;
            let found = match zotero {
                true => citations::in_zotero(&service, children, &query).await,
                false => citations::search(&service.processes, children, &query, &path).await,
            };
            let marked = |reference: Candidate| FoundReference {
                in_bibliography: bibs.iter().find_map(|bib| cite::entry_for(bib, &reference)),
                reference,
            };
            reply.send(found.map(|found| found.into_iter().map(marked).collect()));
        });
    }

    /// Reads what identifies a paper from its PDF, which can be anywhere.
    pub fn reference_in_pdf(&self, path: PathBuf, reply: Pending<PdfReference>) {
        let (service, children) = (Arc::clone(&self.core.service), self.core.children);
        tokio::spawn(async move {
            reply.send(citations::in_pdf(&service, children, &path).await);
        });
    }

    /// The bibliographies the main file names, else the project's first `.bib`.
    fn bibliographies(&self) -> Vec<String> {
        let scan = Arc::clone(
            &self
                .tree
                .scan
                .read()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let mut bibs = (self.tree.main.as_deref())
            .map_or_else(Vec::new, |main| project::bibliographies(&scan, main));
        if bibs.is_empty() {
            let mut own: Vec<&String> = self
                .tree
                .files
                .iter()
                .filter(|file| file_kind(file) == FileKind::Bib)
                .collect();
            own.sort();
            bibs.extend(own.into_iter().take(1).cloned());
        }
        bibs
    }

    /// The bibliographies with their text as the session sees it.
    pub(super) fn bibliography_texts(&self) -> Vec<(String, String)> {
        let (root, docs) = (&self.core.project.root, self.docs.handles());
        let bibs = self.bibliographies().into_iter();
        bibs.filter_map(|bib| Some((bib.clone(), current_text(&docs, root, &bib)?)))
            .collect()
    }

    /// The shown document's text, after saving every edit and closing documents a failed save had kept open, so every
    /// other file's text is on disk.
    pub fn text_to_edit(&mut self) -> Result<Option<OpenText>, CoreError> {
        let unsettled = |doc: &&Doc| doc.conflict.is_some();
        if let Some(doc) = self.docs.values().find(unsettled) {
            return Err(CoreError::conflict(messages::changed_on_disk(&doc.path)));
        }
        self.docs.save_first(&mut self.core)?;
        self.close_hidden();
        let shown = self.docs.open.as_ref().and_then(|path| self.docs.get(path));
        Ok(shown.map(|doc| {
            let (text, version) = doc.doc.snapshot();
            OpenText {
                path: doc.path.clone(),
                text,
                version,
            }
        }))
    }

    /// Replaces each place `found` gives in the files `chosen` with `to`, as `edit_files` does.
    fn edit_project(
        &mut self,
        agent: bool,
        chosen: impl Fn(&str) -> bool + Send + 'static,
        found: impl Fn(&str, &str) -> Vec<Place> + Send + 'static,
        to: String,
    ) -> Result<Then<ProjectEdits>, CoreError> {
        let found = move |rel: &str, text: &str| {
            let places = found(rel, text).into_iter();
            places.map(|place| (place, to.clone())).collect()
        };
        self.edit_files(agent, chosen, found)
    }

    /// Saves first, so the version taken before the edits has every change, and plans the edits once it's taken,
    /// against what's open then: each place `found` gives in the files `chosen`, replaced with its text.
    ///
    /// For an agent every file is edited on disk, the shown document's included, and the editor takes them as a
    /// change on disk: no edit is left for an app to apply.
    pub(super) fn edit_files(
        &mut self,
        agent: bool,
        chosen: impl Fn(&str) -> bool + Send + 'static,
        found: impl Fn(&str, &str) -> Replacements + Send + 'static,
    ) -> Result<Then<ProjectEdits>, CoreError> {
        self.text_to_edit()?;
        Ok(Box::new(move |actor, snapshot| {
            let open = actor.text_to_edit()?.filter(|_| !agent);
            let edits = open
                .as_ref()
                .filter(|open| chosen(&open.path))
                .and_then(|open| {
                    let lines = Text::new(&open.text).lines;
                    let edit = |(place, text): (Place, String)| TextEdit {
                        start: lines[place.line as usize - 1] + place.column,
                        length: place.length,
                        text,
                    };
                    let edits: Vec<TextEdit> = found(&open.path, &open.text)
                        .into_iter()
                        .map(edit)
                        .collect();
                    (!edits.is_empty()).then(|| DocumentEdits {
                        path: open.path.clone(),
                        version: open.version,
                        edits,
                        agent: None,
                    })
                });
            let open_path = open.as_ref().map(|open| open.path.as_str());
            let written =
                projects::replace_in_files(&actor.core.project, open_path, &chosen, &found)?;
            actor.wrote(&written, agent);
            Ok(ProjectEdits {
                edits,
                written,
                snapshot,
            })
        }))
    }
}

pub(crate) struct OpenText {
    pub path: String,
    pub text: String,
    pub version: u64,
}
