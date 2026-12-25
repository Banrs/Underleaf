mod files;
mod history;
mod library;
mod opened;
mod search;
mod symbols;
mod tree;

use std::fs::File;
use std::io::ErrorKind::{NotFound, PermissionDenied};
use std::io::Read;
use std::path::Path;

use texlocal_latex::diff::{DiffLine, compare};

use crate::error::CoreError;
use crate::paths::fold_case;
use crate::process::MAX_OUTPUT;
use crate::{file_text, messages};

pub(crate) const MAX_FILES: usize = 20_000;

pub(crate) use files::{
    Planned, copy_paths, inside, remove_links, untrash, write_all, write_creating,
};
pub use files::{RenameResult, create_free, rename_entry};
pub(crate) use history::{
    History, Job, MAX_KEPT, Reason, Snapshot, Taken, first_version, put_back,
};
pub use library::{
    ProjectInfo, create_project, free_project_name, list_projects, put_back_project,
    rename_project, trash_project,
};
pub(crate) use library::{
    RestorationProject, guess_main_file, main_candidate, name_project, new_project, project_folder,
    real_path, restoration_project,
};
pub use opened::{Opening, forget_folder, open_path};
pub(crate) use opened::{find as find_opened, is_opened};
pub(crate) use search::{Replacements, replace_in_files};
pub use search::{SearchGroup, Written, search_project};
pub use symbols::{Files, scan_facts};
pub use tree::{TreeNode, file_tree};
pub(crate) use tree::{shown, walk};

fn skip_unreadable<T>(result: std::io::Result<T>) -> Result<Option<T>, CoreError> {
    match result {
        Err(err) if matches!(err.kind(), NotFound | PermissionDenied) => Ok(None),
        result => Ok(Some(result?)),
    }
}

pub(crate) fn read_capped(path: &Path, cap: u64) -> Result<Option<Vec<u8>>, CoreError> {
    let Some(file) = skip_unreadable(File::open(path))? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    let read = skip_unreadable(file.take(cap.saturating_add(1)).read_to_end(&mut bytes))?;
    Ok(read.filter(|&len| len as u64 <= cap).map(|_| bytes))
}

/// Keep only as much as the Git and zip diff readers need to tell a file is too large.
pub(crate) fn read_for_diff(path: &Path) -> Result<Option<Vec<u8>>, CoreError> {
    let file = match File::open(path) {
        Err(err) if err.kind() == NotFound => return Ok(None),
        file => file.map_err(CoreError::at(path))?,
    };
    let mut bytes = Vec::new();
    file.take(MAX_OUTPUT)
        .read_to_end(&mut bytes)
        .map_err(CoreError::at(path))?;
    Ok(Some(bytes))
}

/// As in Git, look for a NUL in the first 8,000 bytes.
pub(crate) const BINARY_PREFIX: usize = 8000;

pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(BINARY_PREFIX)].contains(&0)
}

pub(crate) fn diff(path: &str, old: Vec<u8>, new: Vec<u8>) -> Result<Vec<DiffLine>, CoreError> {
    let text = |bytes: Vec<u8>| match bytes {
        _ if bytes.len() as u64 >= MAX_OUTPUT => {
            Err(CoreError::bad_request(messages::too_large(path)))
        }
        _ if is_binary(&bytes) => Err(CoreError::bad_request(messages::not_text(path))),
        bytes => Ok(file_text(bytes)),
    };
    Ok(compare(&text(old)?, &text(new)?))
}

pub(crate) fn is_litter(name: &str) -> bool {
    name.starts_with("._")
        || name.starts_with(crate::LITTER)
        || matches!(
            fold_case(name).as_str(),
            ".git" | ".hg" | ".svn" | ".ds_store" | "__macosx"
        )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_history_folder_is_litter() {
        assert!(super::is_litter(crate::HISTORY_DIR));
    }
}
