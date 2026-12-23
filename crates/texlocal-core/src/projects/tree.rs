use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind::{NotFound, PermissionDenied};
use std::iter::{self, Peekable};
use std::path::{Path, PathBuf};
use std::vec::IntoIter;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::{FileKind, file_kind};

use super::skip_unreadable;
use crate::error::CoreError;
use crate::paths::{Project, identity, same_folded, utf8_name};
use crate::settings::read_settings;

#[derive(Serialize, JsonSchema)]
pub struct TreeNode {
    pub name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<FileKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<Self>>,
    pub main: bool,
}

pub(crate) struct Entry {
    pub path: PathBuf,
    pub rel: String,
    pub name: String,
    pub dir: bool,
    /// A link, or reached through a linked folder.
    pub link: bool,
}

pub(crate) fn listed(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    !name.starts_with('.')
}

pub(crate) fn shown(project: &Project, rel: &str) -> bool {
    listed(rel) && !project.builds_in(rel)
}

fn entries(
    root: &Path,
    folder: Option<&Entry>,
    keep: &dyn Fn(&str) -> bool,
    whole: bool,
) -> Result<IntoIter<Entry>, CoreError> {
    let (dir, linked) = folder.map_or((root, false), |f| (&*f.path, f.link));
    let read = match fs::read_dir(dir) {
        Err(err) if dir == root => return Err(err.into()),
        Err(err) if err.kind() == NotFound || !whole && err.kind() == PermissionDenied => {
            return Ok(Vec::new().into_iter());
        }
        read => read.map_err(CoreError::at(dir))?,
    };
    let mut out = Vec::new();
    for entry in read {
        let Some(entry) = skip_unreadable(entry)? else {
            continue;
        };
        let path = entry.path();
        let name = match utf8_name(&path) {
            Ok(name) => name.to_owned(),
            Err(err) if whole => return Err(err),
            Err(_) => continue,
        };
        // What `relative` would make of the path, without walking the root's components for every entry.
        let rel = folder.map_or_else(|| name.clone(), |f| format!("{}/{name}", f.rel));
        let Some(kind) = skip_unreadable(entry.file_type())? else {
            continue;
        };
        let symlink = kind.is_symlink();
        let dir = kind.is_dir() || symlink && path.is_dir();
        if keep(&rel) && (dir || kind.is_file() || symlink && path.is_file()) {
            out.push(Entry {
                path,
                rel,
                name,
                dir,
                link: linked || symlink,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out.into_iter())
}

/// What `root` holds, each folder before its own contents. A linked folder is walked only the first time it's met,
/// so a link to itself or to a folder above it doesn't loop. Stop at the first error.
pub(crate) fn walk(
    root: &Path,
    keep: impl Fn(&str) -> bool,
    whole: bool,
) -> impl Iterator<Item = Result<Entry, CoreError>> {
    let mut walked: HashSet<_> = identity(root).into_iter().collect();
    // A folder that can't be read waits here as its error, so the folder itself is given first.
    let mut folders = vec![entries(root, None, &keep, whole)];
    iter::from_fn(move || {
        loop {
            let mut folder = match folders.pop()? {
                Ok(folder) => folder,
                Err(err) => return Some(Err(err)),
            };
            let Some(entry) = folder.next() else {
                continue;
            };
            folders.push(Ok(folder));
            if entry.dir {
                let first = identity(&entry.path).is_some_and(|id| walked.insert(id));
                if entry.link && !first {
                    continue;
                }
                folders.push(entries(root, Some(&entry), &keep, whole));
            }
            return Some(Ok(entry));
        }
    })
}

pub(super) fn shown_files(project: &Project) -> impl Iterator<Item = Result<Entry, CoreError>> {
    walk(&project.root, |rel| shown(project, rel), false)
        .filter(|entry| !matches!(entry, Ok(entry) if entry.dir))
}

pub fn file_tree(project: &Project) -> Result<Vec<TreeNode>, CoreError> {
    /// The nodes whose paths start with `folder`, which ends in a slash unless it's the root's.
    fn nodes(entries: &mut Peekable<IntoIter<Entry>>, folder: &str, main: &str) -> Vec<TreeNode> {
        let mut found = Vec::new();
        while let Some(entry) = entries.next_if(|entry| entry.rel.starts_with(folder)) {
            let inside = format!("{}/", entry.rel);
            found.push(TreeNode {
                main: !entry.dir && same_folded(&entry.rel, main),
                path: entry.rel,
                kind: (!entry.dir).then(|| file_kind(&entry.name)),
                name: entry.name,
                children: entry.dir.then(|| nodes(entries, &inside, main)),
            });
        }
        found
    }
    let main = read_settings(&project.settings).main_file;
    let entries = walk(&project.root, |rel| shown(project, rel), false);
    let entries: Vec<_> = entries.collect::<Result<_, _>>()?;
    Ok(nodes(&mut entries.into_iter().peekable(), "", &main))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rels(root: &Path, whole: bool) -> Result<Vec<String>, CoreError> {
        walk(root, listed, whole)
            .map(|entry| Ok(entry?.rel))
            .collect()
    }

    #[test]
    fn a_nested_files_rel_is_joined_with_slashes_and_a_hidden_folder_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["a/b.tex", "a/.git/c.tex", "d.tex"] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        assert_eq!(rels(dir.path(), false).unwrap(), ["a", "a/b.tex", "d.tex"]);
    }
}
