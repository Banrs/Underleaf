use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use texlocal_latex::facts::{self, Facts};
use texlocal_latex::templates::ProjectTemplate;
use texlocal_latex::{FileKind, file_kind};
use zip::ZipArchive;
use zip::result::ZipError;

use crate::messages;
use crate::paths::{
    self, Project, after_entry, fold_case, in_folder, normalize_segments, rel_key, same_folded,
    ui_file, within,
};
use crate::projects::{self, ProjectInfo, is_litter, walk};
use crate::service::Service;
use crate::settings::{Engine, SettingsPatch, copy_ui, read_settings, write_settings};
use crate::zipexport::{left_out, private};
use crate::{BUILD_DIR, CoreError, SETTINGS_FILE, atomic, sys};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ImportConflict {
    Replace,
    KeepBoth,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Imported {
    pub existing: Vec<Clash>,
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Clash {
    pub path: String,
    pub keep_both: String,
}

enum Source {
    File(PathBuf),
    Zip(usize),
}

const MAX_UNZIPPED: u128 = 1 << 30;

// Check engine-specific packages before packages that work with either engine.
const ENGINE_PACKAGES: [(Engine, &[&str]); 3] = [
    (Engine::Xelatex, &["xeCJK", "mathspec"]),
    (Engine::Lualatex, &["luacode", "luatexja", "luaotfload"]),
    (
        Engine::Xelatex,
        &["fontspec", "unicode-math", "polyglossia"],
    ),
];

pub(crate) fn import_files(
    project: &Project,
    dir: &str,
    paths: &[PathBuf],
    conflict: Option<ImportConflict>,
    // Refuses a destination before anything is written.
    allowed: impl Fn(&str) -> Result<(), CoreError>,
) -> Result<Imported, CoreError> {
    let mut files = Vec::new();
    for abs in paths {
        let name = paths::utf8_name(abs)?;
        let meta = fs::metadata(abs).map_err(CoreError::at(abs))?;
        if meta.is_file() {
            files.push((name.to_owned(), abs.clone()));
        } else if meta.is_dir() {
            let keep = |rel: &str| !rel.split('/').any(is_litter) && !abs.join(rel).is_symlink();
            for entry in walk(abs, keep, true) {
                let entry = entry?;
                if !entry.dir {
                    files.push((in_folder(name, &entry.rel), entry.path));
                }
            }
        }
    }
    let (rels, taken) = validate(files.iter().map(|(path, _)| path.as_str()))?;
    let root = &project.root;
    let replace = conflict == Some(ImportConflict::Replace);
    let main = replace.then(|| read_settings(&project.settings).main_file);
    for rel in &rels {
        let rel = rel_key(&in_folder(dir, rel))?;
        paths::safe_write_path(project, &rel)?;
        allowed(&rel)?;
        if let Some(main) = &main
            && let Some(taken) = occupant(root, &rel)
        {
            check_replacement(main, &taken, &rel)?;
        }
    }
    let existing = clashes(&root.join(rel_key(dir).unwrap_or_default()), &rels, taken);
    if conflict.is_none() && !existing.is_empty() {
        return Ok(Imported {
            existing,
            paths: Vec::new(),
        });
    }
    let renamed: HashMap<String, &str> = match conflict {
        Some(ImportConflict::KeepBoth) => (existing.iter())
            .map(|clash| (fold_case(&clash.path), clash.keep_both.as_str()))
            .collect(),
        _ => HashMap::new(),
    };
    let mut written = Vec::new();
    for (path, source) in files {
        let path = keep_both(&path, &renamed).unwrap_or(path);
        let path = in_folder(dir, &path);
        save(project, &path, &source, replace)?;
        written.push(path);
    }
    Ok(Imported {
        existing,
        paths: written,
    })
}

pub(crate) fn validate<'a>(
    files: impl Iterator<Item = &'a str>,
) -> Result<(Vec<String>, HashSet<String>), CoreError> {
    let mut seen = HashSet::new();
    let mut folders = HashSet::new();
    let mut rels = Vec::new();
    for file in files {
        let rel = rel_key(file)?;
        let key = fold_case(&rel);
        let parents = || key.match_indices('/').map(|(i, _)| &key[..i]);
        if !seen.insert(key.clone())
            || folders.contains(&key)
            || parents().any(|parent| seen.contains(parent))
        {
            return Err(CoreError::bad_request(messages::same_place()));
        }
        folders.extend(parents().map(str::to_string));
        rels.push(rel);
    }
    seen.extend(folders);
    Ok((rels, seen))
}

fn clashes(base: &Path, rels: &[String], mut taken: HashSet<String>) -> Vec<Clash> {
    let mut seen = HashSet::new();
    let paths = rels.iter().filter_map(|rel| occupant(base, rel));
    let paths = paths.filter(|path| seen.insert(path.clone()));
    let clash = |path: String| {
        let keep_both = projects::copy_paths(&path)
            .skip(1)
            .find(|free| {
                fs::symlink_metadata(base.join(free)).is_err() && taken.insert(fold_case(free))
            })
            .expect("a free name");
        Clash { path, keep_both }
    };
    paths.map(clash).collect()
}

/// Where a path goes when it, or a folder it is in, clashes and is `renamed`.
fn keep_both(path: &str, renamed: &HashMap<String, &str>) -> Option<String> {
    ends(path).find_map(|end| {
        let new = renamed.get(&fold_case(&path[..end]))?;
        Some(format!("{new}{}", &path[end..]))
    })
}

/// Where the name of each folder a path is in ends, then its own.
fn ends(path: &str) -> impl Iterator<Item = usize> {
    let folders = path.match_indices('/').map(|(end, _)| end);
    folders.chain([path.len()])
}

pub(crate) fn occupant(base: &Path, rel: &str) -> Option<String> {
    for end in ends(rel) {
        let abs = base.join(&rel[..end]);
        let meta = fs::symlink_metadata(&abs).ok()?;
        if end == rel.len() || !(meta.is_dir() || abs.is_dir()) {
            return Some(rel[..end].to_string());
        }
    }
    None
}

fn check_replacement(main: &str, taken: &str, incoming: &str) -> Result<(), CoreError> {
    match after_entry(main, taken) {
        Some(rest) if !rest.is_empty() => Err(CoreError::conflict(messages::main_file_inside())),
        Some(_) if !same_folded(taken, incoming) => {
            Err(CoreError::conflict(messages::main_file_trash()))
        }
        _ => Ok(()),
    }
}

fn save(project: &Project, rel: &str, source: &Path, replace: bool) -> Result<(), CoreError> {
    let root = &project.root;
    let abs = paths::safe_write_path(project, rel)?;
    let folder = abs.ancestors().skip(1).find(|dir| dir.is_dir());
    let (mut file, temp) = atomic::create_temp(folder.unwrap_or(root))?;
    let mut origin = File::open(source).map_err(CoreError::at(source))?;
    io::copy(&mut origin, &mut file)?;
    file.sync_all()?;
    drop(file);
    let rel = rel_key(rel)?;
    if let Some(taken) = occupant(root, &rel) {
        if !replace {
            return Err(CoreError::conflict(messages::exists_already(taken)));
        }
        check_replacement(&read_settings(&project.settings).main_file, &taken, &rel)?;
        sys::trash(&root.join(taken))?;
    }
    fs::create_dir_all(abs.parent().unwrap_or(root))?;
    sys::rename_exclusive(&temp, &abs)?;
    let _ = temp.keep();
    Ok(())
}

struct Opened {
    base: String,
    zip: Option<ZipArchive<File>>,
    files: Vec<(String, Source)>,
    main: Option<String>,
}

/// A zip's files, each by its path and its place in the zip.
pub(crate) type Zipped = Vec<(String, usize)>;

/// A zip opened for reading and the files it holds, without what a project never takes from one.
pub(crate) fn zip_files(src: &Path) -> Result<(ZipArchive<File>, Zipped), CoreError> {
    let file = File::open(src).map_err(CoreError::at(src))?;
    let mut zip = ZipArchive::new(file).map_err(|err| match err {
        ZipError::Io(err) => CoreError::at(src)(err),
        err => CoreError::bad_request(messages::not_a_zip(file_name(src), err)),
    })?;
    if zip.len() > projects::MAX_FILES {
        let stem = src.file_stem().unwrap_or_default().to_string_lossy();
        return Err(CoreError::bad_request(messages::zip_too_many_files(stem)));
    }
    let mut files = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        let Ok(name) = entry.name() else { continue };
        let name = name.replace('\\', "/");
        let segments = match normalize_segments(&name, messages::path_escapes) {
            Ok(s) if entry.is_file() && !s.is_empty() && !name.contains('\0') => s,
            _ => continue,
        };
        if !segments.iter().any(|s| projects::is_litter(s)) {
            files.push((segments.join("/"), i));
        }
    }
    Ok((zip, files))
}

/// Drops the folder that holds every file, as a zip of a folder has one.
pub(crate) fn without_top_folder<T>(files: &mut [(String, T)]) {
    let top = (files.first()).and_then(|(path, _)| Some(format!("{}/", path.split_once('/')?.0)));
    if let Some(top) = top.filter(|top| files.iter().all(|(path, _)| path.starts_with(top))) {
        for (path, _) in files {
            path.drain(..top.len());
        }
    }
}

/// Refuses files that unpack to more than a project holds.
pub(crate) fn check_unzipped(
    zip: &mut ZipArchive<File>,
    entries: impl IntoIterator<Item = usize>,
) -> Result<(), CoreError> {
    let mut unzipped = 0;
    for i in entries {
        unzipped += u128::from(zip.by_index_raw(i)?.size());
    }
    if unzipped > MAX_UNZIPPED {
        return Err(CoreError::bad_request(messages::zip_too_large()));
    }
    Ok(())
}

/// Unpacks one file of a zip into `dest`, no further than the size the zip gives for it.
pub(crate) fn unzip(
    zip: &mut ZipArchive<File>,
    i: usize,
    dest: &mut impl Write,
) -> Result<(), CoreError> {
    let mut entry = zip.by_index(i)?;
    let size = entry.size();
    if io::copy(&mut Read::take(&mut entry, size + 1), dest)? > size {
        return Err(CoreError::bad_request(messages::zip_too_large()));
    }
    Ok(())
}

fn open(src: &Path) -> Result<Opened, CoreError> {
    let stem = src
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let ext = src.extension().map(|ext| fold_case(&ext.to_string_lossy()));
    if ext.as_deref() == Some("zip") {
        let (zip, mut files) = zip_files(src)?;
        without_top_folder(&mut files);
        let files = files.into_iter().map(|(path, i)| (path, Source::Zip(i)));
        return Ok(Opened {
            base: stem,
            zip: Some(zip),
            files: files.collect(),
            main: None,
        });
    }
    let path = paths::utf8_name(src)?.to_owned();
    if file_kind(&path) != FileKind::Tex {
        return Err(CoreError::bad_request(messages::not_a_project(&path)));
    }
    Ok(Opened {
        base: stem,
        zip: None,
        main: Some(path.clone()),
        files: vec![(path, Source::File(src.to_path_buf()))],
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn magic_comments(file: &Path) -> (Option<String>, Option<String>) {
    let Ok(file) = File::open(file) else {
        return (None, None);
    };
    let lines = io::BufReader::new(file).lines().take(facts::MAGIC_LINES);
    facts::magic_comments(&lines.map_while(Result::ok).collect::<Vec<_>>().join("\n"))
}

pub(crate) fn guessed_settings(
    root: &Path,
    chosen: Option<&str>,
) -> Result<SettingsPatch, CoreError> {
    let chosen = chosen.filter(|main| projects::main_candidate(main));
    let (named_root, program) = chosen
        .map(|chosen| magic_comments(&root.join(chosen)))
        .unwrap_or_default();
    let named_root = named_root
        .and_then(|named| paths::safe_rel_file(&named).ok())
        .filter(|rel| root.join(rel).is_file());
    let main = match named_root.or(chosen.map(str::to_owned)) {
        Some(main) => Some(main),
        None => projects::guess_main_file(root)?,
    };
    let main_path = main.as_ref().map(|main| root.join(main));
    let program = program.or_else(|| magic_comments(main_path.as_ref()?).1);
    let program = program.unwrap_or_default().to_lowercase();
    let named = [
        ("xelatex", Engine::Xelatex),
        ("lualatex", Engine::Lualatex),
        ("pdflatex", Engine::Pdflatex),
    ]
    .into_iter()
    .find_map(|(name, engine)| program.contains(name).then_some(engine));
    let engine = named.or_else(|| {
        let facts = Facts::read(&fs::read_to_string(main_path?).ok()?, FileKind::Tex);
        let loads = |names: &[&str]| facts.packages.iter().any(|p| names.contains(&p.as_str()));
        let needed = ENGINE_PACKAGES.into_iter().find(|(_, names)| loads(names));
        needed.map(|(engine, _)| engine)
    });
    Ok(SettingsPatch {
        main_file: main,
        engine,
        ..SettingsPatch::default()
    })
}

pub(crate) fn import_project(service: &Service, src: &Path) -> Result<ProjectInfo, CoreError> {
    let Opened {
        base,
        mut zip,
        mut files,
        main,
    } = open(src)?;
    files.retain(|(path, _)| !within(path, BUILD_DIR) && !private(path));
    if !files
        .iter()
        .any(|(path, _)| file_kind(path) == FileKind::Tex)
    {
        return Err(CoreError::bad_request(messages::no_tex(file_name(src))));
    }

    projects::new_project(service, &base, |root| {
        write_files(root, &files, zip.as_mut())?;
        let mut settings = guessed_settings(root, main.as_deref())?;
        if settings.main_file.is_none() {
            let (file, content) = ProjectTemplate::Blank.files()[0];
            fs::write(root.join(file), content)?;
            settings.main_file = Some(file.into());
        }
        write_settings(&root.join(SETTINGS_FILE), &settings)
    })
}

fn write_files(
    root: &Path,
    files: &[(String, Source)],
    mut zip: Option<&mut ZipArchive<File>>,
) -> Result<(), CoreError> {
    validate(files.iter().map(|(path, _)| path.as_str()))?;
    if let Some(zip) = zip.as_deref_mut() {
        let zipped = files.iter().filter_map(|(_, source)| match source {
            Source::Zip(i) => Some(*i),
            Source::File(_) => None,
        });
        check_unzipped(zip, zipped)?;
    }
    for (path, source) in files {
        let abs = root.join(rel_key(path)?);
        fs::create_dir_all(abs.parent().unwrap_or(root))?;
        let mut dest = BufWriter::new(File::create_new(abs)?);
        match source {
            Source::File(path) => {
                let mut origin = File::open(path).map_err(CoreError::at(path))?;
                io::copy(&mut origin, &mut dest)?;
            }
            Source::Zip(i) => unzip(zip.as_mut().expect("a zip source"), *i, &mut dest)?,
        }
        dest.flush()?;
    }
    Ok(())
}

pub(crate) fn duplicate_project(
    service: &Service,
    id: &str,
    name: &str,
) -> Result<ProjectInfo, CoreError> {
    if projects::is_opened(id) {
        return Err(CoreError::conflict(messages::opened_not_duplicated()));
    }
    let source = service.project(id)?;
    let root = &source.root;
    let mut files = Vec::new();
    for entry in walk(root, |rel| !left_out(&source, rel), true) {
        let entry = entry?;
        if !entry.dir {
            files.push((entry.rel, Source::File(entry.path)));
        }
    }
    let copy = projects::new_project(service, name, |copy| {
        write_files(copy, &files, None)?;
        match fs::copy(root.join(SETTINGS_FILE), copy.join(SETTINGS_FILE)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            copied => Ok(copied.map(drop)?),
        }
    })?;
    copy_ui(&source, &ui_file(&service.state_dir, &copy.id));
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replacement_can_write_the_main_file_but_cannot_replace_its_ancestor() {
        let main = "chapters/main.tex";
        assert!(check_replacement(main, main, main).is_ok());
        assert!(check_replacement(main, "chapters", "chapters").is_err());
    }

    #[test]
    fn everything_in_a_folder_whose_name_a_file_has_goes_in_the_renamed_folder() {
        let base = tempfile::tempdir().unwrap();
        fs::write(base.path().join("figs"), "").unwrap();
        let rels = ["figs/a.png", "figs/deep/b.png", "figs-2"].map(str::to_owned);
        let (rels, taken) = validate(rels.iter().map(String::as_str)).unwrap();
        let clashes = clashes(base.path(), &rels, taken);
        let clash = |clash: &Clash| (clash.path.clone(), clash.keep_both.clone());
        let expected = ("figs".to_owned(), "figs-3".to_owned());
        assert_eq!(clashes.iter().map(clash).collect::<Vec<_>>(), [expected]);
        let renamed = HashMap::from([("figs".to_owned(), "figs-3")]);
        let kept = rels.iter().map(|rel| keep_both(rel, &renamed));
        let expected = [Some("figs-3/a.png"), Some("figs-3/deep/b.png"), None];
        assert!(kept.eq(expected.map(|path| path.map(str::to_owned))));
    }
}
