use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;

use texlocal_latex::cite::PdfReference;
use texlocal_latex::facts::{Facts, Place};
use texlocal_latex::logparse::Fix;
use texlocal_latex::lookup::Candidate;
use texlocal_latex::message::Message;
use texlocal_latex::search::Query;
use texlocal_latex::syntax::{self, SymbolKind, Text, TextEdit};
use texlocal_latex::{FileKind, cite};

use super::actor::Actor;
use super::documents::Doc;
use super::history::Then;
use super::scans::usages_in;
use super::{Msg, Pending};
use crate::messages;
use crate::projects::{self, Reason, Replacements, Written};
use crate::settings::{Engine, SettingsPatch};
use crate::{CoreError, citations, packages};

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

#[derive(Default, Serialize, JsonSchema)]
pub(crate) struct AgentFixed {
    // What adding a package changed, with the version before it.
    edits: Option<ProjectEdits>,
    // The TeX Live package installed.
    installed: Option<String>,
}

impl From<AgentFixed> for Option<Fixed> {
    fn from(fixed: AgentFixed) -> Self {
        let edits = fixed.edits.and_then(|added| added.edits);
        Some(Fixed { edits })
    }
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

    /// Applies a fix a build offered, but never turns shell escape on for an agent.
    pub fn fix<T>(&mut self, fix: Fix, agent: bool, reply: Pending<T>)
    where
        T: Default + From<AgentFixed> + Serialize + 'static,
    {
        let patch = match fix {
            Fix::Install(file) => {
                let (service, children) = (Arc::clone(&self.core.service), self.core.children);
                tokio::spawn(async move {
                    let path = service.tool_paths().0;
                    let installed =
                        packages::install_package(&service.processes, children, &file, &path).await;
                    reply.send(match installed {
                        // The person closed the password prompt, which needs no message.
                        Err(err) if !agent && err.kind == crate::ErrorKind::Denied => {
                            Ok(T::default())
                        }
                        installed => installed.map(|package| {
                            T::from(AgentFixed {
                                installed: Some(package),
                                ..AgentFixed::default()
                            })
                        }),
                    });
                });
                return;
            }
            Fix::AddPackage(name) => {
                let added = self.add_package(name, agent).map(|add| -> Then<T> {
                    Box::new(|actor, snapshot| {
                        let edits = Some(add(actor, snapshot)?);
                        Ok(T::from(AgentFixed {
                            edits,
                            ..AgentFixed::default()
                        }))
                    })
                });
                return self.versioned(agent, Some(Reason::AddPackage), added, reply);
            }
            Fix::ShellEscape if agent => {
                let refused = messages::shell_escape_not_for_agents();
                return reply.send(Err(CoreError::bad_request(refused)));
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
        let set = self.set_settings(&patch, false);
        reply.send(set.map(|()| T::from(AgentFixed::default())));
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
        self.add_entries(
            agent,
            Reason::AddCitation,
            reply,
            move |bibs| {
                let tidied = cite::tidy(&fetched, keyed, |key| bibs.taken(key))
                    .ok_or_else(|| CoreError::bad_request(messages::no_bibtex()))?;
                let (doi, eprint) = (tidied.doi.as_deref(), tidied.eprint.as_deref());
                for (file, text) in &bibs.files {
                    let key = match doi.or(eprint) {
                        Some(_) => cite::find_entry(text, doi, eprint),
                        None => cite::find_work(text, &tidied.entry),
                    };
                    if let Some(key) = key {
                        return Ok((
                            AddedCitation {
                                key,
                                file: file.clone(),
                                edits: None,
                            },
                            String::new(),
                        ));
                    }
                }
                let added = AddedCitation {
                    key: tidied.key,
                    file: bibs.target(),
                    edits: None,
                };
                Ok((added, tidied.entry))
            },
            |answer, edits| answer.edits = Some(edits),
        );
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

    /// Finds references by words, in Crossref and PubMed or in Zotero, off the actor, marking those the bibliography
    /// has already.
    pub fn find_references(
        &self,
        query: String,
        zotero: bool,
        reply: Pending<Vec<FoundReference>>,
    ) {
        let bibs = match self.bibliography() {
            Ok(bibs) => bibs.files,
            Err(error) => return reply.send(Err(error)),
        };
        let (service, children) = (Arc::clone(&self.core.service), self.core.children);
        tokio::spawn(async move {
            let path = service.tool_paths().0;
            let found = match zotero {
                true => citations::in_zotero(&service, children, &query).await,
                false => citations::search(&service.processes, children, &query, &path).await,
            };
            let marked = |reference: Candidate| FoundReference {
                in_bibliography: bibs
                    .iter()
                    .find_map(|(_, bib)| cite::entry_for(bib, &reference)),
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
