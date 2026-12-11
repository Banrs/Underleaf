use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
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
use crate::settings::{Engine, granted, read_settings};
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
            if entry.dir {
                let modified = fs::metadata(&entry.path).and_then(|meta| meta.modified());
                writer.add_directory(format!("{}/", entry.rel), options(modified))?;
            } else {
                match add_file(&mut writer, &entry.rel, &entry.path, for_arxiv) {
                    Err(err) if err.kind == crate::ErrorKind::NotFound => {}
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
    let main = safe_rel_file(&settings.main_file)?;
    let read = |rel: &str| {
        let rel = rel_key(rel).ok().filter(|rel| !left_out(project, rel))?;
        fs::read(project.root.join(rel))
            .ok()
            .map(crate::lossy_string)
    };
    if read(&main).is_none() {
        return Err(CoreError::bad_request(messages::main_file_missing(main)));
    }
    let mut spelt = HashMap::new();
    walk(
        &project.root,
        &|rel| !left_out(project, rel),
        true,
        &mut |entry| {
            if !entry.dir {
                spelt.insert(fold_case(&entry.rel), entry.rel.clone());
            }
            Ok(true)
        },
    )?;
    let found = |rel: &str| spelt.get(&fold_case(&rel_key(rel).ok()?)).cloned();
    let flat = submission::flattened(&main, read, found);
    let text = submission::without_comments(&flat.text);
    let used = submission::used_files(&text, found);
    let mut warnings: Vec<Message> = flat.left.iter().map(messages::input_left).collect();
    let mut findings = Vec::new();
    for file in flat.files.iter().filter(|_| anonymous) {
        let found = submission::anonymity(&read(file).unwrap_or_default()).into_iter();
        findings.extend(found.map(|finding| Finding {
            file: file.clone(),
            ..finding
        }));
    }
    let main_name = main.rsplit('/').next().unwrap_or(&main).to_owned();
    let mut added = vec![(main_name, text.into_bytes())];
    let bbl = settings.output(&project.build, "bbl")?;
    match fs::read(&bbl) {
        Ok(bytes) => added.push((
            bbl.file_name().unwrap_or_default().to_string_lossy().into(),
            bytes,
        )),
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
        Err(_) if used.iter().any(|rel| file_kind(rel) == FileKind::Bib) => {
            warnings.push(messages::no_bbl());
        }
        Err(_) => {}
    }

    if anonymous {
        let texts = used.iter().filter(|rel| is_text(rel));
        let texts = texts.map(|rel| (rel.as_str(), read(rel).unwrap_or_default()));
        let bbl = added[1..].iter();
        let bbl = bbl.map(|(name, bytes)| (name.as_str(), crate::lossy_string(bytes.clone())));
        for (file, text) in texts.chain(bbl) {
            let found = submission::anonymity_as_is(&text).into_iter();
            findings.extend(found.map(|finding| Finding {
                file: file.to_owned(),
                ..finding
            }));
        }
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
        add_file(&mut writer, &rel, &project.root.join(&rel), false)?;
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

/// Adds a file; for arXiv, a LaTeX file without its comment threads, which arXiv would publish with the sources.
fn add_file(
    writer: &mut ZipWriter<File>,
    rel: &str,
    path: &Path,
    for_arxiv: bool,
) -> Result<(), CoreError> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let options = options(meta.modified()).large_file(meta.len() >= 3 << 30);
    let stripped = (for_arxiv && file_kind(rel) == FileKind::Tex)
        .then(|| comments::without_threads(&fs::read_to_string(path).ok()?))
        .flatten();
    writer.start_file(rel, options)?;
    match stripped {
        Some(text) => writer.write_all(text.as_bytes())?,
        None => drop(io::copy(&mut file, writer)?),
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
    let main = safe_rel_file(&settings.main_file)?;
    let readme = json!({
        "spec_version": 1,
        "process": { "compiler": settings.engine },
        "sources": [{ "filename": main, "usage": "toplevel" }],
    });
    let readme = serde_json::to_vec_pretty(&readme).expect("JSON from JSON");
    let mut added = vec![("00README.json".to_owned(), readme)];
    for ext in ["ind", "gls", "acr", "nls", "glstex"] {
        let output = settings.output(&project.build, ext)?;
        match fs::read(&output) {
            Ok(bytes) => {
                let name = output.file_name().unwrap_or_default().to_string_lossy();
                added.push((name.into_owned(), bytes));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(added)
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
