//! A tagged PDF: the switch that asks LaTeX for one in the main file, and the report of what tagging doesn't cover.
//! TeXLocal turns tagging on and reports; what LaTeX can't tag stays for the author.

use std::collections::HashMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::message::Message;
use texlocal_latex::project::Scan;
use texlocal_latex::tagging::{self, Tagging, UndescribedGraphic, UnsupportedPackage, Untagged};

use super::actor::Actor;
use super::edits::ProjectEdits;
use super::history::Then;
use super::scans::{current_text, texts};
use super::{Document, Pending};
use crate::projects::{self, Reason};
use crate::settings::{self, Engine};
use crate::{CoreError, messages};

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaggingFindings {
    // Whether the main file asks LaTeX to tag the PDF.
    tagging: Tagging,
    // What keeps this project's builds from tagging whatever the document holds: a LaTeX from before the `tagging`
    // key, as the last build's log names it, or an engine the tagging code doesn't run on.
    problems: Vec<Message>,
    // The packages the document loads that the LaTeX Project's tagging-status list says don't work with tagging,
    // each where it is first loaded.
    packages: Vec<UnsupportedPackage>,
    // The graphics with no alternative text and not marked as decoration.
    figures: Vec<UndescribedGraphic>,
    // The day the kept copy of the tagging-status list was read, as 2026-12-10.
    list_read: &'static str,
    // The last package name the kept copy reaches, in name order, while it holds only the start of the list: a
    // package named after it isn't checked.
    list_through: Option<&'static str>,
}

impl Actor {
    /// What stands between the project and a tagged PDF, as the editor has its files now.
    pub fn tagging_report(&self, reply: Pending<TaggingFindings>) {
        let Some(main) = self.tree.main.clone() else {
            return reply.send(Err(CoreError::not_found(messages::tagging_no_main())));
        };
        let (project, docs) = (self.core.project.clone(), self.settled_docs());
        let facts = Arc::clone(&self.tree.facts);
        let mut files: Vec<String> = self.tree.files.iter().cloned().collect();
        let latex = self.builds.latex().map(str::to_owned);
        reply.spawn(move || {
            files.sort_unstable();
            let text = current_text(&docs, &project.root, &main).unwrap_or_default();
            let read = projects::scan_facts(&project, &facts, &texts(&docs))?;
            let scan = Scan::new(read, files, Arc::default());
            let Untagged { packages, figures } = tagging::untagged(&scan, &main);
            let old = latex.filter(|latex| tagging::too_old(latex));
            let old = old.map(|latex| messages::latex_too_old_to_tag(latex, tagging::NEEDS_LATEX));
            let engine = settings::read_settings(&project.settings).engine;
            let unfit = (engine == Engine::Xelatex).then(messages::engine_cant_tag);
            Ok(TaggingFindings {
                tagging: tagging::state(&text),
                problems: old.into_iter().chain(unfit).collect(),
                packages,
                figures,
                list_read: tagging::LIST_READ,
                list_through: tagging::LIST_THROUGH,
            })
        });
    }

    /// Turns tagging on or off in the main file, with a version before, unless it is that way already: then nothing
    /// is saved or changed.
    pub fn set_tagging(&mut self, on: bool, agent: bool, reply: Pending<ProjectEdits>) {
        match self.switch_tagging(on, agent) {
            Ok(Some(switch)) if agent => self.as_agent(Ok(switch), reply),
            Ok(Some(switch)) => self.before(Some(Reason::Tagging), Ok(switch), reply),
            Ok(None) => reply.send(Ok(ProjectEdits::default())),
            Err(err) => reply.send(Err(err)),
        }
    }

    /// The open documents, but for those the editor hasn't yet taken the disk's text into: the disk's is the newer.
    fn settled_docs(&self) -> HashMap<String, Document> {
        let mut docs = self.docs.handles();
        docs.retain(|path, _| !self.docs.reloading(path));
        docs
    }

    fn switch_tagging(
        &mut self,
        on: bool,
        agent: bool,
    ) -> Result<Option<Then<ProjectEdits>>, CoreError> {
        let no_main = || CoreError::not_found(messages::tagging_no_main());
        let main = self.tree.main.clone().ok_or_else(no_main)?;
        let (root, docs) = (&self.core.project.root, self.settled_docs());
        let text = current_text(&docs, root, &main).ok_or_else(no_main)?;
        if (tagging::switch(&text, on).map_err(CoreError::conflict)?).is_empty() {
            return Ok(None);
        }
        // The file is read again once the version before is taken; a text the switch can no longer be made in then
        // is left as it is.
        let found = move |_: &str, text: &str| tagging::switch(text, on).unwrap_or_default();
        let switch = self.edit_files(agent, move |rel| rel == main, found)?;
        Ok(Some(switch))
    }
}
