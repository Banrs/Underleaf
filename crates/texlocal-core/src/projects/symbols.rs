use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::Arc;

use texlocal_latex::facts::Facts;
use texlocal_latex::{file_kind, is_source};

use super::skip_unreadable;
use super::tree::{Entry, shown_files};
use crate::error::CoreError;
use crate::paths::Project;
use crate::stamp::Kept;

pub fn scan_facts(
    project: &Project,
    facts: &Files,
    open: &HashMap<String, String>,
) -> Result<BTreeMap<String, Arc<Facts>>, CoreError> {
    let mut files = BTreeMap::new();
    for entry in shown_files(project) {
        let Entry { path, rel, .. } = entry?;
        if !is_source(&rel) {
            continue;
        }
        let kind = file_kind(&rel);
        let found = match open.get(&rel) {
            Some(text) => Some(Arc::new(Facts::read(text, kind))),
            None => skip_unreadable(facts.0.get(&path, |abs| {
                let text = crate::lf(crate::lossy_string(fs::read(abs)?));
                Ok::<_, std::io::Error>(Facts::read(&text, kind))
            }))?,
        };
        files.extend(found.map(|found| (rel, found)));
    }
    Ok(files)
}

pub struct Files(Kept<Facts>);

impl Default for Files {
    fn default() -> Self {
        // Every file of the largest project, as a scan past capacity would read them all again.
        Self(Kept::holding(super::MAX_FILES))
    }
}
