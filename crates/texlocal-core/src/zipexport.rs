use std::cell::OnceCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use schemars::JsonSchema;
use serde::Serialize;
use serde_json::json;
use tempfile::TempPath;
use texlocal_latex::message::Message;
use texlocal_latex::submission::{self, Finding};
use texlocal_latex::syntax::comments;
use texlocal_latex::{FileKind, file_kind, is_text};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::error::CoreError;
use crate::messages;
use crate::paths::{Project, fold_case, rel_key, relative, safe_rel_file, same_folded};
use crate::projects::{is_litter, real_path, walk};
use crate::settings::{Engine, StoredSettings, granted, read_settings};
use crate::{SETTINGS_FILE, atomic, sys};

pub(crate) fn export_zip(
    project: &Project,
    dest: &Path,
    for_arxiv: bool,
    replace: bool,
) -> Result<(), CoreError> {
    let added = match for_arxiv {
        true => arxiv_files(project)?,
        false => Vec::new(),
    };
    let folder = dest.parent().unwrap_or(Path::new("."));
    let (file, temp) = atomic::create_temp(folder).map_err(CoreError::at(dest))?;
    let replaced = |rel: &str| added.iter().any(|(path, _)| same_folded(path, rel));
    let own = dest
        .file_name()
        .and_then(|name| relative(&project.root, &real_path(folder).join(name)));
    let mut writer = ZipWriter::new(file);
    walk(
        &project.root,
        &|rel| !left_out(project, rel) && !replaced(rel) && own.as_deref() != Some(rel),
        true,
        &mut |entry| {
            let target = (for_arxiv && entry.link)
                .then(|| publication_source(project, &entry.rel))
                .transpose()?;
            let path = target.as_ref().unwrap_or(&entry.path);
            if entry.dir {
                let modified = fs::metadata(path).and_then(|meta| meta.modified());
                writer.add_directory(format!("{}/", entry.rel), options(modified))?;
            } else {
                match add_file(&mut writer, &entry.rel, path, for_arxiv) {
                    Err(err) if !for_arxiv && err.kind == crate::ErrorKind::NotFound => {}
                    added => added?,
                }
            }
            Ok(true)
        },
    )?;
    for (rel, bytes) in &added {
        writer.start_file(rel, options(Ok(SystemTime::now())))?;
        writer.write_all(bytes)?;
    }
    writer.finish()?;
    persist(temp, dest, replace)
}

#[derive(Serialize, JsonSchema)]
pub struct ExportedSubmission {
    // The zip's files, the main file first.
    pub files: Vec<String>,
    // What to see to before sending it: a bibliography without its .bbl, inputs left as they are.
    pub warnings: Vec<Message>,
    // What gives an anonymous submission away, when one was asked for.
    pub findings: Vec<Finding>,
}

/// Writes a copy for a journal to a zip at `dest`, over a file there only if `replace`: the main file with its inputs
/// read in and without comments, the last build's `.bbl` beside it, and the project's files it uses. With
/// `anonymous`, what gives an anonymous submission away in the files read in, and in the `.bbl` and the text files
/// that go as they are.
pub(crate) fn export_submission(
    project: &Project,
    dest: &Path,
    anonymous: bool,
    replace: bool,
) -> Result<ExportedSubmission, CoreError> {
    let settings = read_settings(&project.settings);
    let main = publication_main(project, &settings)?;
    let mut spelt = HashMap::new();
    walk(
        &project.root,
        &|rel| !left_out(project, rel),
        true,
        &mut |entry| {
            if entry.link && entry.dir {
                publication_source(project, &entry.rel)?;
            }
            if !entry.dir {
                spelt.insert(fold_case(&entry.rel), entry.rel.clone());
            }
            Ok(true)
        },
    )?;
    let found = |rel: &str| spelt.get(&fold_case(&rel_key(rel).ok()?)).cloned();
    // A missing input is left in the source with a warning. An unreadable one must never be
    // flattened with replacement characters or silently skipped in an anonymous submission.
    let failed = OnceCell::new();
    let read = |rel: &str| {
        let rel = rel_key(rel).ok().filter(|rel| !left_out(project, rel))?;
        if rel != main && !project.root.join(&rel).is_file() {
            return None;
        }
        publication_source(project, &rel)
            .and_then(|path| read_tex(File::open(path)?, &rel))
            .map_err(|err| failed.get_or_init(|| err))
            .ok()
    };
    let flat = submission::flattened(&main, read, found);
    let text = submission::without_comments(&flat.text);
    let used = submission::used_files(&text, found);
    let mut warnings: Vec<Message> = flat.left.iter().map(messages::input_left).collect();
    let main_name = main.rsplit('/').next().unwrap_or(&main).to_owned();
    let mut added = vec![(main_name, text.into_bytes())];
    match build_file(project, &settings, "bbl")? {
        Some(file) => added.push(file),
        None if used.iter().any(|rel| file_kind(rel) == FileKind::Bib) => {
            warnings.push(messages::no_bbl());
        }
        None => {}
    }
    let mut findings = Vec::new();
    if anonymous {
        let mut report = |file: &str, found: Vec<Finding>| {
            findings.extend(found.into_iter().map(|finding| Finding {
                file: file.to_owned(),
                ..finding
            }));
        };
        for file in &flat.files {
            report(file, submission::anonymity(&read(file).unwrap_or_default()));
        }
        let as_is = |bytes: &[u8]| submission::anonymity_as_is(&String::from_utf8_lossy(bytes));
        for file in used.iter().filter(|rel| is_text(rel)) {
            report(file, as_is(&fs::read(publication_source(project, file)?)?));
        }
        for (file, bytes) in &added[1..] {
            report(file, as_is(bytes));
        }
    }
    if let Some(error) = failed.into_inner() {
        return Err(error);
    }

    let folder = dest.parent().unwrap_or(Path::new("."));
    let (file, temp) = atomic::create_temp(folder).map_err(CoreError::at(dest))?;
    let mut writer = ZipWriter::new(file);
    let mut files = Vec::new();
    for (name, bytes) in added {
        writer.start_file(&name, options(Ok(SystemTime::now())))?;
        writer.write_all(&bytes)?;
        files.push(name);
    }
    for rel in used {
        add_file(&mut writer, &rel, &publication_source(project, &rel)?, true)?;
        files.push(rel);
    }
    writer.finish()?;
    persist(temp, dest, replace)?;
    Ok(ExportedSubmission {
        files,
        warnings,
        findings,
    })
}

/// Moves a finished export into place, over a file there only if `replace`.
pub(crate) fn persist(temp: TempPath, dest: &Path, replace: bool) -> Result<(), CoreError> {
    let persisted = match replace {
        true => temp.persist(dest),
        false => temp.persist_noclobber(dest),
    };
    persisted.map_err(|err| match err.error.kind() {
        io::ErrorKind::AlreadyExists => {
            CoreError::conflict(messages::exists_already(dest.display()))
        }
        _ => CoreError::at(dest)(err.error),
    })
}

/// Publishing a project must not follow aliases to private files or sources outside it.
fn publication_source(project: &Project, rel: &str) -> Result<PathBuf, CoreError> {
    let path = fs::canonicalize(project.root.join(rel))?;
    if relative(&project.root, &path).is_none_or(|path| left_out(project, &path)) {
        return Err(CoreError::bad_request(messages::not_in_project(rel)));
    }
    Ok(path)
}

fn publication_main(project: &Project, settings: &StoredSettings) -> Result<String, CoreError> {
    let main = safe_rel_file(&settings.main_file)?;
    if left_out(project, &main) || !project.root.join(&main).is_file() {
        return Err(CoreError::bad_request(messages::main_file_missing(main)));
    }
    Ok(main)
}

fn read_tex(file: File, rel: &str) -> Result<String, CoreError> {
    io::read_to_string(file).map_err(|err| match err.kind() {
        io::ErrorKind::InvalidData => CoreError::bad_request(messages::not_utf8_file(rel)),
        _ => CoreError::at(Path::new(rel))(err),
    })
}

/// Publishing strips comment threads. Only a plain zip copies the original TeX unmodified.
fn add_file(
    writer: &mut ZipWriter<File>,
    rel: &str,
    path: &Path,
    publish: bool,
) -> Result<(), CoreError> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let options = options(meta.modified()).large_file(meta.len() >= 3 << 30);
    writer.start_file(rel, options)?;
    if publish
        && (file_kind(rel) == FileKind::Tex || file_kind(&path.to_string_lossy()) == FileKind::Tex)
    {
        let text = read_tex(file, rel)?;
        let source = text.trim_start_matches('\u{feff}');
        writer.write_all(&text.as_bytes()[..text.len() - source.len()])?;
        let stripped = comments::without_threads(source);
        writer.write_all(stripped.as_deref().unwrap_or(source).as_bytes())?;
    } else {
        io::copy(&mut file, writer)?;
    }
    Ok(())
}

fn arxiv_files(project: &Project) -> Result<Vec<(String, Vec<u8>)>, CoreError> {
    let settings = read_settings(&project.settings);
    if granted(project) {
        return Err(CoreError::conflict(messages::arxiv_shell_escape()));
    }
    if settings.engine == Engine::Lualatex {
        return Err(CoreError::conflict(messages::arxiv_lualatex()));
    }
    let main = publication_main(project, &settings)?;
    let readme = json!({
        "spec_version": 1,
        "process": { "compiler": settings.engine },
        "sources": [{ "filename": main, "usage": "toplevel" }],
    });
    let readme = serde_json::to_vec_pretty(&readme).expect("JSON from JSON");
    let mut added = vec![("00README.json".to_owned(), readme)];
    for ext in ["ind", "gls", "acr", "nls", "glstex"] {
        added.extend(build_file(project, &settings, ext)?);
    }
    Ok(added)
}

fn build_file(
    project: &Project,
    settings: &StoredSettings,
    ext: &str,
) -> Result<Option<(String, Vec<u8>)>, CoreError> {
    let output = settings.output(&project.build, ext)?;
    let name = output.file_name().unwrap_or_default().to_string_lossy();
    if output.is_symlink() || project.build.is_symlink() {
        return Err(CoreError::bad_request(messages::not_in_project(name)));
    }
    match fs::read(&output) {
        Ok(bytes) => Ok(Some((name.into_owned(), bytes))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

pub(crate) fn left_out(project: &Project, rel: &str) -> bool {
    project.builds_in(rel) || private(rel)
}

pub(crate) fn private(rel: &str) -> bool {
    fold_case(rel) == SETTINGS_FILE || rel.split('/').any(is_litter)
}

fn options(modified: io::Result<SystemTime>) -> SimpleFileOptions {
    fn local(modified: SystemTime) -> Option<zip::DateTime> {
        let (year, month, day, hour, minute, second) = sys::local_time(modified)?;
        zip::DateTime::from_date_and_time(year, month, day, hour, minute, second).ok()
    }
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let date = modified.ok().and_then(local);
    date.map_or(options, |date| options.last_modified_time(date))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::fs::symlink;

    use super::*;

    fn project(folder: &Path) -> Project {
        let root = folder.canonicalize().unwrap().join("paper");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("main.tex"), "\\input{part}\n").unwrap();
        Project {
            settings: root.join(SETTINGS_FILE),
            ui: root.join("ui.json"),
            build: root.join(crate::BUILD_DIR),
            history: root.join(crate::HISTORY_DIR),
            root,
        }
    }

    #[test]
    fn invalid_tex_does_not_publish_threads_or_replace_the_previous_export() {
        let folder = tempfile::tempdir().unwrap();
        let project = project(folder.path());
        let zip = folder.path().join("paper.zip");
        let source = b"% TODO: private\ncaf\xe9\n";
        fs::write(project.root.join("part.tex"), source).unwrap();
        fs::write(&zip, "old").unwrap();
        assert!(export_zip(&project, &zip, true, true).is_err());
        assert!(export_submission(&project, &zip, true, true).is_err());
        assert_eq!(fs::read(&zip).unwrap(), b"old");
        export_zip(&project, &zip, false, true).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
        let mut raw = Vec::new();
        archive
            .by_name("part.tex")
            .unwrap()
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw, source);
    }

    #[test]
    fn publishing_checks_link_targets_and_preserves_the_bom_before_a_thread() {
        let folder = tempfile::tempdir().unwrap();
        let project = project(folder.path());
        let zip = folder.path().join("paper.zip");
        let link = project.root.join("part.tex");
        let outside = folder.path().join("elsewhere.tex");
        fs::write(&outside, "private").unwrap();
        symlink(&outside, &link).unwrap();
        assert!(export_submission(&project, &zip, false, false).is_err());
        assert!(export_zip(&project, &zip, true, false).is_err());
        assert!(!zip.exists());

        // The journal copy takes only used files, but arXiv would still include this one.
        let unused = project.root.join("unused.tex");
        fs::rename(&link, &unused).unwrap();
        export_submission(&project, &zip, false, false).unwrap();
        assert!(export_zip(&project, &zip, true, true).is_err());
        fs::remove_file(unused).unwrap();

        fs::write(
            project.root.join("source.tex"),
            "\u{feff}% TODO: private\nok",
        )
        .unwrap();
        symlink("source.tex", link).unwrap();
        export_submission(&project, &zip, false, true).unwrap();
        export_zip(&project, &zip, true, true).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
        let text = io::read_to_string(archive.by_name("part.tex").unwrap()).unwrap();
        assert_eq!(text, "\u{feff}ok");
    }
}
