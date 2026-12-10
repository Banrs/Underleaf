//! Documents of the formats Pandoc reads made into projects: Pandoc reads the document into its tree, the rich model
//! takes the tree, and its writer writes the LaTeX.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::message::Message;
use texlocal_latex::rich::{pandoc as tree, write};
use texlocal_latex::{FileKind, file_kind, same_folded};
use zip::ZipArchive;

use crate::error::CoreError;
use crate::messages;
use crate::paths;
use crate::projects::{self, ProjectInfo, copy_paths};
use crate::service::Service;
use crate::settings::{SettingsPatch, write_settings};
use crate::{SETTINGS_FILE, pandoc, sys};

const MAX_DOCUMENT: u64 = 200 << 20;
/// How much of a Word or OpenDocument file's XML is scanned for what Pandoc leaves out.
const MAX_SCANNED: u64 = 64 << 20;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportedDocument {
    pub project: ProjectInfo,
    pub left_out: Vec<LeftOut>,
}

#[derive(Serialize, JsonSchema)]
pub struct LeftOut {
    pub what: Message,
    pub count: usize,
}

/// Makes a project of a document: its main file, its images in `figures`, its references in `references.bib`, and a
/// first version named for it.
pub(crate) async fn import(service: &Service, path: &Path) -> Result<ImportedDocument, CoreError> {
    let name = paths::utf8_name(path)?.to_owned();
    let meta = fs::metadata(path).map_err(CoreError::at(path))?;
    if file_kind(&name) == FileKind::Tex {
        return Err(CoreError::bad_request(messages::latex_already(&name)));
    }
    if !meta.is_file() {
        return Err(CoreError::bad_request(messages::not_a_document(&name)));
    }
    if meta.len() > MAX_DOCUMENT {
        return Err(CoreError::bad_request(messages::document_too_large(&name)));
    }
    let pandoc = pandoc::found(service).await?;
    let (processes, path_env) = (&service.processes, service.tool_paths().0);
    let temp = tempfile::tempdir()?;
    let mut input = path.to_path_buf();
    if extension(path) == "doc" {
        input = temp.path().join("converted.docx");
        sys::docx_from_doc(processes, path, &input, &path_env).await?;
    }
    // A document read in a sandbox reads no other file, such as one an image names.
    let read = |to: &str, output: &Path| {
        let mut command = pandoc::command(&pandoc, &path_env);
        command.arg("--sandbox").arg(&input);
        if extension(&input) == "docx" {
            // Recovers citations that Zotero, Mendeley and EndNote left in their fields.
            command.args(["--from", "docx+citations"]);
        }
        command.args(["--to", to, "--output"]).arg(output);
        command
    };
    let (json, bib, media) = (
        temp.path().join("tree.json"),
        temp.path().join("references.bib"),
        temp.path().join("media"),
    );
    let mut reading = read("json", &json);
    reading.arg("--extract-media").arg(&media);
    let (read, referenced) = tokio::try_join!(
        pandoc::run(processes, None, reading),
        pandoc::run(processes, None, read("bibtex", &bib)),
    )?;
    match read {
        (0, said) if !said.contains("Could not deduce format") => {}
        // Pandoc's code for a format it has no reader for.
        (0 | 21, _) => return Err(CoreError::bad_request(messages::not_a_document(&name))),
        (_, said) => return Err(pandoc::failed(&said)),
    }
    let references = match referenced {
        (0, _) => fs::read_to_string(&bib).unwrap_or_default(),
        _ => String::new(),
    };
    let media = fs::canonicalize(&media).ok();
    let mut figures: Vec<(PathBuf, String)> = Vec::new();
    let figure = |src: &str| {
        let source = fs::canonicalize(src).ok()?;
        if !media
            .as_ref()
            .is_some_and(|media| source.starts_with(media))
            || !source.is_file()
        {
            return None;
        }
        if let Some((_, rel)) = figures.iter().find(|(taken, _)| *taken == source) {
            return Some(rel.clone());
        }
        let wanted = format!("figures/{}", safe(source.file_name()?.to_str()?));
        let mut free = copy_paths(&wanted);
        let rel = free.find(|rel| !figures.iter().any(|(_, taken)| same_folded(taken, rel)))?;
        figures.push((source, rel.clone()));
        Some(rel)
    };
    let document =
        tree::read(&fs::read_to_string(&json)?, figure).map_err(CoreError::bad_request)?;
    let main = write::document(&document, !references.trim().is_empty());
    let mut left_out = document.left_out;
    left_out.extend(unread(&input));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let project = projects::new_project(service, &stem, |root| {
        fs::write(root.join("main.tex"), &main)?;
        for (source, rel) in &figures {
            let to = root.join(paths::rel_key(rel)?);
            fs::create_dir_all(to.parent().unwrap_or(root))?;
            fs::copy(source, to)?;
        }
        if !references.trim().is_empty() {
            fs::write(root.join("references.bib"), &references)?;
        }
        write_settings(&root.join(SETTINGS_FILE), &SettingsPatch::default())
    })?;
    // History keeps it quietly or not at all, as it does every version.
    let named = messages::imported_from(&name).text;
    let _ = service
        .project(&project.id)
        .and_then(|made| projects::first_version(&made, named));
    let left_out = left_out
        .into_iter()
        .map(|(what, count)| LeftOut { what, count });
    Ok(ImportedDocument {
        project,
        left_out: left_out.collect(),
    })
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_ascii_lowercase()
}

/// A file's name with only letters, digits, dots, dashes and underscores, which `\includegraphics` takes as they are.
fn safe(name: &str) -> String {
    let kept = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    let mut safe: String = name
        .chars()
        .map(|c| if kept(c) { c } else { '-' })
        .collect();
    if !safe.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        safe.insert_str(0, "image");
    }
    safe
}

/// What Pandoc reads past without a word in a Word or OpenDocument file, counted in the XML that holds the text:
/// tracked changes, which it takes as accepted, comments and text boxes.
fn unread(path: &Path) -> Vec<(Message, usize)> {
    let Ok(mut zip) = File::open(path)
        .map_err(zip::result::ZipError::from)
        .and_then(ZipArchive::new)
    else {
        return Vec::new();
    };
    let mut xml = |name: &str| {
        let mut xml = String::new();
        if let Ok(entry) = zip.by_name(name) {
            let _ = entry.take(MAX_SCANNED).read_to_string(&mut xml);
        }
        xml
    };
    // Word keeps a copy of each text box for older readers, which would count it twice.
    let word = without_fallbacks(&xml("word/document.xml"));
    let (notes, odt) = (xml("word/comments.xml"), xml("content.xml"));
    let count = |xml: &str, tags: &[&str]| {
        tags.iter()
            .map(|tag| xml.matches(tag).count())
            .sum::<usize>()
    };
    let counted = [
        (
            messages::tracked_changes(),
            count(&word, &["<w:ins ", "<w:del "]) + count(&odt, &["<text:changed-region "]),
        ),
        (
            messages::comments(),
            count(&notes, &["<w:comment "])
                + count(&odt, &["<office:annotation>", "<office:annotation "]),
        ),
        (
            messages::text_boxes(),
            count(&word, &["<w:txbxContent"]) + count(&odt, &["<draw:text-box"]),
        ),
    ];
    counted
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .collect()
}

fn without_fallbacks(xml: &str) -> String {
    let mut parts = xml.split("<mc:Fallback");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        kept.push_str(
            part.split_once("</mc:Fallback>")
                .map_or("", |(_, after)| after),
        );
    }
    kept
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    fn zipped(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn counted(path: &Path) -> Vec<(String, usize)> {
        let unread = unread(path).into_iter();
        unread.map(|(what, count)| (what.text, count)).collect()
    }

    #[test]
    fn tracked_changes_comments_and_text_boxes_are_counted_in_word_and_opendocument_files() {
        let dir = tempfile::tempdir().unwrap();
        let box_ = "<w:txbxContent><w:p/></w:txbxContent>";
        let document = format!(
            "<w:body><w:ins w:id=\"1\"><w:r/></w:ins><w:del w:id=\"2\"><w:r><w:delText>x</w:delText></w:r></w:del>\
             <mc:AlternateContent><mc:Choice>{box_}</mc:Choice><mc:Fallback>{box_}</mc:Fallback></mc:AlternateContent>\
             </w:body>"
        );
        let comments = "<w:comments><w:comment w:id=\"0\"/><w:comment w:id=\"1\"/></w:comments>";
        let docx = dir.path().join("a.docx");
        zipped(
            &docx,
            &[
                ("word/document.xml", &document),
                ("word/comments.xml", comments),
            ],
        );
        let expected = [
            ("Tracked changes, taken as accepted".to_owned(), 2),
            ("Comments".to_owned(), 2),
            ("Text boxes".to_owned(), 1),
        ];
        assert_eq!(counted(&docx), expected);

        let content = "<office:text><text:tracked-changes><text:changed-region text:id=\"c1\"/></text:tracked-changes>\
             <office:annotation><text:p/></office:annotation><office:annotation-end/></office:text>";
        let odt = dir.path().join("a.odt");
        zipped(&odt, &[("content.xml", content)]);
        let expected = [
            ("Tracked changes, taken as accepted".to_owned(), 1),
            ("Comments".to_owned(), 1),
        ];
        assert_eq!(counted(&odt), expected);

        let markdown = dir.path().join("a.md");
        fs::write(&markdown, "<w:ins ").unwrap();
        assert!(counted(&markdown).is_empty());
    }

    #[test]
    fn an_images_name_keeps_only_what_includegraphics_takes() {
        assert_eq!(safe("rId21.png"), "rId21.png");
        assert_eq!(safe("my figure (1).png"), "my-figure--1-.png");
        assert_eq!(safe(".hidden.png"), "image.hidden.png");
    }
}
