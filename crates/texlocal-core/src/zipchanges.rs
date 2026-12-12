use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;
use sha2::{Digest, Sha256};
use texlocal_latex::diff::DiffLine;
use zip::ZipArchive;

use crate::import::{check_unzipped, occupant, unzip, validate, without_top_folder, zip_files};
use crate::paths::{
    Project, RelPath, fold_case, relative, safe_path, safe_write_path, same_folded,
};
use crate::process::MAX_OUTPUT;
use crate::projects::{
    self, BINARY_PREFIX, MAX_KEPT, Planned, inside, is_binary, real_path, untrash, walk, write_all,
};
use crate::settings::read_settings;
use crate::zipexport::left_out;
use crate::{CoreError, lf, messages, newline, sys};

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZipChanges {
    // Whether the zip holds the project's main file where the project has it, as a later copy of the project does.
    pub same_project: bool,
    // The files that differ, by path.
    pub files: Vec<ZipChange>,
    // How many files the two hold alike. Line endings alone don't make two texts differ.
    pub same: u32,
    // Stands for what the zip held when it was compared. Accepting gives it back, and is refused once the zip holds
    // anything else.
    pub compared: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ZipChange {
    pub path: String,
    pub change: ZipChangeKind,
    // Not text on one side or the other, so its lines can't be shown.
    pub binary: bool,
    // Too large on one side or the other for its lines to be shown.
    pub too_large: bool,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ZipChangeKind {
    // Only the zip has it.
    Added,
    Changed,
    // Only the project has it.
    Missing,
}

/// What accepting chosen files comes to: those to write, each with the zip's bytes for it, and those to move to the
/// Trash.
pub(crate) struct Accepted {
    pub write: Vec<(String, Vec<u8>)>,
    pub trash: Vec<String>,
}

/// Whether a path is one the comparison covers: what History keeps of a project and an export holds of it.
fn covered(project: &Project, rel: &str) -> bool {
    !rel.split('/').any(|name| name.starts_with('.')) && !left_out(project, rel)
}

/// Hash a file once, forking the digest only if a text file needs line endings normalized.
#[derive(Default)]
struct Sum {
    size: u64,
    bytes: Sha256,
    binary: bool,
    text: Option<Sha256>,
    after_cr: bool,
}

/// What a file comes to: its length, a hash of its bytes, and for text a hash of it with LF line endings.
struct Summed {
    size: u64,
    bytes: [u8; 32],
    text: Option<[u8; 32]>,
}

impl Sum {
    fn of(bytes: &[u8]) -> Summed {
        let mut sum = Self::default();
        sum.take(bytes);
        sum.done()
    }

    fn take(&mut self, bytes: &[u8]) {
        let head =
            BINARY_PREFIX.saturating_sub(usize::try_from(self.size).unwrap_or(BINARY_PREFIX));
        self.binary |= bytes[..bytes.len().min(head)].contains(&0);
        if !self.binary && self.text.is_none() && bytes.contains(&b'\r') {
            self.text = Some(self.bytes.clone());
        }
        self.bytes.update(bytes);
        self.size += bytes.len() as u64;
        let Some(text) = &mut self.text else { return };
        if !self.after_cr && !bytes.contains(&b'\r') {
            return text.update(bytes);
        }
        let mut ended = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            match byte {
                b'\n' if self.after_cr => {}
                b'\r' => ended.push(b'\n'),
                byte => ended.push(byte),
            }
            self.after_cr = byte == b'\r';
        }
        text.update(&ended);
    }

    fn done(self) -> Summed {
        let bytes = self.bytes.finalize().into();
        let text = (!self.binary).then(|| self.text.map_or(bytes, |text| text.finalize().into()));
        Summed {
            size: self.size,
            bytes,
            text,
        }
    }
}

impl Write for Sum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.take(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Summed {
    fn same(&self, other: &Self) -> bool {
        self.bytes == other.bytes || self.text.is_some() && self.text == other.text
    }

    fn binary(&self) -> bool {
        self.text.is_none()
    }

    fn too_large(&self) -> bool {
        self.size >= MAX_OUTPUT
    }
}

/// A zip beside the open project.
struct Beside {
    zip: ZipArchive<File>,
    // Sorted by the zip's spelling for a stable digest, with each file's project path and zip index.
    zipped: BTreeMap<String, (String, usize)>,
    // The project's files that are compared.
    files: BTreeMap<String, PathBuf>,
    main: String,
}

struct Unzipped {
    sums: BTreeMap<String, Summed>,
    kept: Vec<(String, Vec<u8>)>,
    compared: String,
}

impl Beside {
    fn open(project: &Project, src: &Path) -> Result<Self, CoreError> {
        let (mut zip, mut zipped) = zip_files(src)?;
        let main = read_settings(&project.settings).main_file;
        // A project that keeps everything in one folder has that folder in its zip too, where it wraps nothing.
        if !zipped
            .iter()
            .any(|(path, _)| path.starts_with('.') || same_folded(path, &main))
        {
            without_top_folder(&mut zipped);
        }
        // A zip kept in the project isn't a file to replace or trash.
        let own = relative(&project.root, &real_path(src));
        let included = |rel: &str| {
            covered(project, rel) && own.as_ref().is_none_or(|own| !same_folded(rel, own))
        };
        zipped.retain(|(path, _)| included(path));
        check_unzipped(&mut zip, zipped.iter().map(|&(_, i)| i))?;
        validate(zipped.iter().map(|(path, _)| path.as_str()))?;
        let mut files = BTreeMap::new();
        walk(&project.root, &included, false, &mut |entry| {
            if !entry.dir {
                files.insert(entry.rel.clone(), entry.path.clone());
            }
            Ok(true)
        })?;
        // Where names fold together, a zip's file takes the place of the project's file spelt another way.
        let spelt: HashMap<String, &String> = (files.keys().rev())
            .map(|path| (fold_case(path), path))
            .collect();
        let zipped = zipped.into_iter().map(|(path, i)| {
            let at = match spelt.get(&fold_case(&path)) {
                Some(&at) if !files.contains_key(&path) => at.clone(),
                _ => path.clone(),
            };
            (path, (at, i))
        });
        Ok(Self {
            zipped: zipped.collect(),
            zip,
            files,
            main,
        })
    }

    /// Reads every file of the zip once: what each comes to, the bytes of those `kept`, and what they all come to
    /// together, which a later reading gives again only if the zip still holds the same.
    fn read(&mut self, kept: impl Fn(&str) -> bool) -> Result<Unzipped, CoreError> {
        let (mut sums, mut bytes) = (BTreeMap::new(), Vec::new());
        let mut listing = Vec::new();
        for (path, (at, i)) in &self.zipped {
            let sum = if kept(at) {
                let mut file = Vec::new();
                unzip(&mut self.zip, *i, &mut file)?;
                let sum = Sum::of(&file);
                bytes.push((at.clone(), file));
                sum
            } else {
                let mut sum = Sum::default();
                unzip(&mut self.zip, *i, &mut sum)?;
                sum.done()
            };
            listing.extend_from_slice(path.as_bytes());
            listing.push(0);
            listing.extend_from_slice(&sum.bytes);
            sums.insert(at.clone(), sum);
        }
        Ok(Unzipped {
            sums,
            kept: bytes,
            compared: crate::sha256(&listing),
        })
    }

    /// What the project's file comes to, with the text of an open document for it.
    fn ours(
        &self,
        path: &str,
        edited: &HashMap<String, String>,
    ) -> Result<Option<Summed>, CoreError> {
        let Some(abs) = self.files.get(path) else {
            return Ok(None);
        };
        if let Some(text) = edited.get(path) {
            return Ok(Some(Sum::of(text.as_bytes())));
        }
        let mut file = match File::open(abs) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            file => file.map_err(CoreError::at(abs))?,
        };
        let mut sum = Sum::default();
        io::copy(&mut file, &mut sum).map_err(CoreError::at(abs))?;
        Ok(Some(sum.done()))
    }
}

/// How a zip differs from the project, whose open documents count as `edited` has them. Nothing is written.
pub(crate) fn changes(
    project: &Project,
    src: &Path,
    edited: &HashMap<String, String>,
) -> Result<ZipChanges, CoreError> {
    let mut beside = Beside::open(project, src)?;
    let Unzipped { sums, compared, .. } = beside.read(|_| false)?;
    let (mut files, mut same) = (Vec::new(), 0);
    for (path, theirs) in &sums {
        let ours = beside.ours(path, edited)?;
        let change = match &ours {
            Some(ours) if ours.same(theirs) => {
                same += 1;
                continue;
            }
            Some(_) => ZipChangeKind::Changed,
            None => ZipChangeKind::Added,
        };
        files.push(ZipChange {
            path: path.clone(),
            change,
            binary: theirs.binary() || ours.as_ref().is_some_and(Summed::binary),
            too_large: theirs.too_large() || ours.as_ref().is_some_and(Summed::too_large),
        });
    }
    // The main file stays whatever the zip holds, so it's never offered as one to lose.
    let lacked = |path: &&String| !sums.contains_key(*path) && !same_folded(path, &beside.main);
    for path in beside.files.keys().filter(lacked) {
        if let Some(ours) = beside.ours(path, edited)? {
            files.push(ZipChange {
                path: path.clone(),
                change: ZipChangeKind::Missing,
                binary: ours.binary(),
                too_large: ours.too_large(),
            });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ZipChanges {
        same_project: sums.keys().any(|path| same_folded(path, &beside.main)),
        files,
        same,
        compared,
    })
}

/// The lines by which the zip's file differs from the project's: those added are the zip's, those removed the
/// project's. A file one side lacks is empty there.
pub(crate) fn diff(
    project: &Project,
    src: &Path,
    path: &str,
    edited: Option<String>,
) -> Result<Vec<DiffLine>, CoreError> {
    let mut beside = Beside::open(project, src)?;
    let theirs = match beside.zipped.values().find(|(at, _)| at == path) {
        Some(&(_, i)) if beside.zip.by_index_raw(i)?.size() >= MAX_OUTPUT => {
            return Err(CoreError::bad_request(messages::too_large(path)));
        }
        Some(&(_, i)) => {
            let mut bytes = Vec::new();
            unzip(&mut beside.zip, i, &mut bytes)?;
            Some(bytes)
        }
        None => None,
    };
    let ours = match (edited, beside.files.get(path)) {
        (Some(text), Some(_)) => Some(text.into_bytes()),
        (_, Some(abs)) => projects::read_for_diff(abs)?,
        (_, None) => None,
    };
    if theirs.is_none() && ours.is_none() {
        return Err(CoreError::not_found(messages::no_zip_change(path)));
    }
    projects::diff(path, ours.unwrap_or_default(), theirs.unwrap_or_default())
}

/// Reads the zip again for the files chosen of it, refusing a zip that no longer holds what `compared` stands for.
/// The bytes it gives are among those it has just checked.
pub(crate) fn accepted(
    project: &Project,
    src: &Path,
    paths: &[RelPath],
    compared: &str,
) -> Result<Accepted, CoreError> {
    let mut beside = Beside::open(project, src)?;
    let chosen: BTreeSet<&str> = paths.iter().map(|path| path.0.as_str()).collect();
    let unzipped = beside.read(|path| chosen.contains(path))?;
    if unzipped.compared != compared {
        let name = src.file_name().unwrap_or_default().to_string_lossy();
        return Err(CoreError::conflict(messages::zip_changed(name)));
    }
    let root = fs::canonicalize(&project.root)?;
    let mut targets = BTreeSet::from([real_path(src)]);
    let mut trash = Vec::new();
    for path in chosen {
        let ours = beside.files.get(path);
        let theirs = unzipped.sums.get(path);
        if theirs.is_none() {
            if ours.is_none() || same_folded(path, &beside.main) {
                return Err(CoreError::bad_request(messages::no_zip_change(path)));
            }
            trash.push(path.to_owned());
        }
        // An open document receives an edit directly and never goes through write().
        let abs = root.join(path);
        if !inside(&root, &abs) {
            return Err(CoreError::bad_request(messages::zip_leads_out(path)));
        }
        // Writes follow links, including links in the parent of a new file. A second name
        // must not overwrite the zip, a private file or another accepted change.
        let target = real_path(&abs);
        if relative(&root, &target).is_none_or(|rel| {
            !covered(project, &rel) || theirs.is_none() && same_folded(&rel, &beside.main)
        }) || !targets.insert(target)
        {
            return Err(CoreError::bad_request(messages::no_zip_change(path)));
        }
        // History skips large files both when taking a version and when restoring it.
        if let Some(abs) = ours
            && (fs::metadata(abs)?.len() > MAX_KEPT
                || theirs.is_some_and(|file| file.size > MAX_KEPT))
        {
            return Err(CoreError::bad_request(messages::too_large_to_keep(path)));
        }
    }
    Ok(Accepted {
        write: unzipped.kept,
        trash,
    })
}

/// The zip's text with the line endings of the project's file, so that endings alone never change one.
fn with_endings(bytes: Vec<u8>, was: &[u8]) -> Vec<u8> {
    let (Ok(was), false, false) = (str::from_utf8(was), is_binary(was), is_binary(&bytes)) else {
        return bytes;
    };
    match String::from_utf8(bytes) {
        Ok(text) => lf(text).replace('\n', newline(was)).into_bytes(),
        Err(err) => err.into_bytes(),
    }
}

/// Writes the zip's files, all or none, passing over those the project has alike. Says which it wrote.
pub(crate) fn write(
    project: &Project,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<String>, CoreError> {
    let root = fs::canonicalize(&project.root)?;
    write_all(files, |(rel, bytes)| {
        let abs = safe_write_path(project, &rel)?;
        if !inside(&root, &abs) {
            return Err(CoreError::bad_request(messages::zip_leads_out(&rel)));
        }
        if let Some(taken) = occupant(&project.root, &rel)
            && (taken != rel || abs.is_dir())
        {
            return Err(CoreError::conflict(messages::exists_already(taken)));
        }
        if fs::metadata(&abs).is_ok_and(|meta| meta.len() > MAX_KEPT) {
            return Err(CoreError::bad_request(messages::too_large_to_keep(&rel)));
        }
        let was = match fs::read(&abs) {
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            read => Some(read?),
        };
        let bytes = match &was {
            Some(was) => with_endings(bytes, was),
            None => bytes,
        };
        if was.is_some() && bytes.len() as u64 > MAX_KEPT {
            return Err(CoreError::bad_request(messages::too_large_to_keep(&rel)));
        }
        let changed = was.as_ref() != Some(&bytes);
        Ok(changed.then_some(Planned {
            abs,
            bytes,
            was,
            done: rel,
        }))
    })
}

/// Moves files to the Trash, all or none, passing over one that is gone already. Says where each went.
pub(crate) fn trash(
    project: &Project,
    paths: Vec<String>,
) -> Result<Vec<(String, PathBuf)>, CoreError> {
    let root = fs::canonicalize(&project.root)?;
    let mut trashed = Vec::new();
    for path in paths {
        let moved = safe_path(&project.root, &path).and_then(|abs| {
            if fs::symlink_metadata(&abs).is_err() {
                return Ok(None);
            }
            if !abs.parent().is_some_and(|folder| inside(&root, folder)) {
                return Err(CoreError::bad_request(messages::zip_leads_out(&path)));
            }
            sys::trash(&abs).map(Some)
        });
        match moved {
            Ok(to) => trashed.extend(to.map(|to| (path, to))),
            Err(err) => {
                put_back(project, &trashed);
                return Err(err);
            }
        }
    }
    Ok(trashed)
}

/// Puts back what `trash` moved, when what was to follow it failed.
pub(crate) fn put_back(project: &Project, trashed: &[(String, PathBuf)]) {
    for (path, to) in trashed {
        let _ = untrash(to, &project.root.join(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_comes_to_the_same_whatever_its_line_endings_and_however_it_is_read() {
        let (lf, crlf) = (Sum::of(b"a\nb\n\nc"), Sum::of(b"a\r\nb\r\n\r\nc"));
        assert!(lf.same(&crlf) && lf.bytes != crlf.bytes);
        let mut split = Sum::default();
        split.take(b"a");
        split.take(b"\r");
        split.take(b"\nb\r\n\r");
        split.take(b"\nc");
        let split = split.done();
        assert_eq!((split.bytes, split.text), (crlf.bytes, crlf.text));
        assert!(Sum::of(b"a\rb").same(&Sum::of(b"a\nb")));
        assert!(!Sum::of(b"a\n\nb").same(&Sum::of(b"a\nb")));
    }

    #[test]
    fn a_file_with_a_nul_near_its_start_is_the_same_only_byte_for_byte() {
        let (lf, crlf) = (Sum::of(b"\0a\nb"), Sum::of(b"\0a\r\nb"));
        assert!(lf.binary() && !lf.same(&crlf) && lf.same(&Sum::of(b"\0a\nb")));
        let mut late = vec![b'a'; BINARY_PREFIX];
        late.push(0);
        assert!(!Sum::of(&late).binary());
        let mut split = Sum::default();
        split.take(&late[..BINARY_PREFIX - 1]);
        split.take(&[0, 0]);
        assert!(split.done().binary());
    }

    #[test]
    fn a_text_written_over_a_file_keeps_the_files_line_endings() {
        assert_eq!(
            with_endings(b"a\nb\n".to_vec(), b"x\r\ny\r\n"),
            b"a\r\nb\r\n"
        );
        assert_eq!(with_endings(b"a\r\nb\r\n".to_vec(), b"x\ny\n"), b"a\nb\n");
        assert_eq!(with_endings(b"\0\r\n".to_vec(), b"x\ny\n"), b"\0\r\n");
        assert_eq!(with_endings(b"a\r\n".to_vec(), b"\0\n"), b"a\r\n");
    }
}
