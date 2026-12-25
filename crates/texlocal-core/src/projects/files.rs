use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;

use crate::atomic::{self, Flush};
use crate::error::CoreError;
use crate::paths::{Project, after_entry, rel_key, safe_path, safe_write_path, same_entry};
use crate::settings::{SettingsPatch, move_ui, read_settings, write_settings};
use crate::stamp::Stamp;
use crate::sys;
use crate::{if_there, messages};

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RenameResult {
    pub from: String,
    pub to: String,
    #[serde(skip)]
    pub main_moved: bool,
}

pub fn create_free(project: &Project, rel: &str, dir: bool) -> Result<String, CoreError> {
    for path in copy_paths(&rel_key(rel)?) {
        let abs = safe_write_path(project, &path)?;
        let error = |err| {
            if dir {
                CoreError::from(err)
            } else {
                write_error(&abs, err)
            }
        };
        (abs.parent().map_or(Ok(()), fs::create_dir_all)).map_err(error)?;

        let made = if dir {
            fs::create_dir(&abs)
        } else {
            fs::File::create_new(&abs).map(drop)
        };
        match made {
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| path).map_err(error),
        }
    }
    unreachable!("a free name")
}

pub(crate) fn write_creating(abs: &Path, contents: &[u8]) -> Result<Stamp, CoreError> {
    abs.parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| atomic::write(abs, contents, Flush::Full))
        .map_err(|err| write_error(abs, err))
}

pub(crate) struct Planned<D> {
    pub abs: PathBuf,
    pub bytes: Vec<u8>,
    pub was: Option<Vec<u8>>,
    pub done: D,
}

impl<D> Planned<D> {
    /// The write of `bytes` over what was there, if it changes that.
    pub fn if_changed(abs: PathBuf, bytes: Vec<u8>, was: Option<Vec<u8>>, done: D) -> Option<Self> {
        (was.as_ref() != Some(&bytes)).then_some(Self {
            abs,
            bytes,
            was,
            done,
        })
    }
}

pub(crate) fn inside(root: &Path, abs: &Path) -> bool {
    for path in abs.ancestors() {
        match fs::symlink_metadata(path) {
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
            Ok(_) => return fs::canonicalize(path).is_ok_and(|real| real.starts_with(root)),
        }
    }
    false
}

/// Removes every link in a folder that only TeXLocal writes in, or the folder itself if it is one: a project can
/// arrive with either, and what is written there stays there.
pub(crate) fn remove_links(folder: &Path) -> std::io::Result<()> {
    if folder.is_symlink() {
        return fs::remove_file(folder);
    }
    for entry in if_there(fs::read_dir(folder))?.into_iter().flatten() {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() || kind.is_symlink() {
            remove_links(&entry.path())?;
        }
    }
    Ok(())
}

pub(crate) fn write_all<T, D>(
    items: impl IntoIterator<Item = T>,
    mut plan: impl FnMut(T) -> Result<Option<Planned<D>>, CoreError>,
) -> Result<Vec<D>, CoreError> {
    let mut written = Vec::new();
    let writing = items.into_iter().try_for_each(|item| {
        if let Some(mut planned) = plan(item)? {
            write_creating(&planned.abs, &planned.bytes)?;
            planned.bytes = Vec::new(); // A rollback needs only what they replaced.
            written.push(planned);
        }
        Ok(())
    });
    if let Err(err) = writing {
        for Planned { abs, was, .. } in &written {
            let _ = match was {
                Some(was) => write_creating(abs, was).map(drop),
                None => fs::remove_file(abs).map_err(CoreError::from),
            };
        }
        return Err(err);
    }
    Ok(written.into_iter().map(|planned| planned.done).collect())
}

fn write_error(abs: &Path, err: std::io::Error) -> CoreError {
    let file = abs.file_name().unwrap_or_default().to_string_lossy();
    let kind = err.kind();
    let fallback = CoreError::from(err);
    let message = match kind {
        ErrorKind::PermissionDenied => {
            let folder = abs.parent().and_then(Path::file_name).unwrap_or_default();
            let folder = folder.to_string_lossy();
            messages::no_permission(file, folder)
        }
        ErrorKind::ReadOnlyFilesystem => messages::read_only_volume(file),
        ErrorKind::StorageFull => messages::disk_full(file),
        _ => messages::not_saved(file, &fallback.message),
    };
    CoreError {
        message,
        ..fallback
    }
}

fn is_under(path: &str, dir: &str) -> bool {
    after_entry(path, dir).is_some_and(|rest| !rest.is_empty())
}

pub(super) fn occupied(src: &Path, dest: &Path) -> bool {
    fs::symlink_metadata(dest).is_ok() && !same_entry(src, dest)
}

pub fn rename_entry(project: &Project, from: &str, to: &str) -> Result<RenameResult, CoreError> {
    let root = &project.root;
    let (src, dest) = (safe_path(root, from)?, safe_write_path(project, to)?);
    let (from, to) = (rel_key(from)?, rel_key(to)?);
    if fs::symlink_metadata(&src).is_err() {
        return Err(CoreError::not_found(messages::not_found()));
    }
    if occupied(&src, &dest) {
        return Err(CoreError::conflict(messages::destination_exists()));
    }
    if is_under(&to, &from) {
        return Err(CoreError::bad_request(messages::into_itself()));
    }
    dest.parent().map_or(Ok(()), fs::create_dir_all)?;
    let main_file = read_settings(&project.settings).main_file;
    let moved = |path: &str| after_entry(path, &from).map(|rest| format!("{to}{rest}"));
    let moved_main = moved(&main_file);
    sys::rename_exclusive(&src, &dest)?;
    if let Some(main_file) = &moved_main
        && let Err(err) = write_settings(
            &project.settings,
            &SettingsPatch {
                main_file: Some(main_file.clone()),
                ..SettingsPatch::default()
            },
        )
    {
        return Err(match sys::rename_exclusive(&dest, &src) {
            Ok(()) => err,
            Err(rollback) => CoreError::internal(messages::rollback_failed(err, rollback)),
        });
    }
    move_ui(&project.ui, moved);
    Ok(RenameResult {
        from,
        to,
        main_moved: moved_main.is_some(),
    })
}

pub(crate) fn untrash(trashed: &Path, to: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(to.parent().unwrap_or(to))?;
    sys::put_back(trashed, to).map_err(|err| match err.kind() {
        ErrorKind::AlreadyExists => {
            let name = to.file_name().unwrap_or_default().to_string_lossy();
            CoreError::conflict(messages::exists_already(name))
        }
        _ => err.into(),
    })
}

pub(crate) fn copy_paths(rel: &str) -> impl Iterator<Item = String> {
    let (parent, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let numbered = move |n: u32| match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{name}-{n}"),
    };
    let copies = std::iter::once(name.to_owned()).chain((2..).map(numbered));
    copies.map(move |copy| match parent {
        "" => copy,
        _ => format!("{parent}/{copy}"),
    })
}
