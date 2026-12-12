//! Documents of the formats Pandoc reads made into projects: Pandoc reads the document into its tree, the rich model
//! takes the tree, and its writer writes the LaTeX. And projects made into Word files, by Pandoc alone.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::cite;
use texlocal_latex::facts::Facts;
use texlocal_latex::message::Message;
use texlocal_latex::rich::write::Script;
use texlocal_latex::rich::{pandoc as tree, write};
use texlocal_latex::{FileKind, file_kind, same_folded};
use zip::ZipArchive;

use crate::error::CoreError;
use crate::messages;
use crate::paths;
use crate::projects::{self, ProjectInfo, copy_paths};
use crate::service::Service;
use crate::settings::{Engine, SettingsPatch, write_settings};
use crate::{SETTINGS_FILE, atomic, pandoc, sys, zipexport};

const MAX_DOCUMENT: u64 = 200 << 20;
const MAX_LIBRARY: u64 = 50 << 20;
/// Commands that only lay out a page, which a Word file has no use for, so their being skipped isn't news.
const LAYOUT: &str = "bibliographystyle bigskip centering cleardoublepage clearpage geometry hspace maketitle \
                      medskip newpage noindent pagebreak pagestyle raggedleft raggedright setlength smallskip \
                      thispagestyle vspace";
/// How much of a Word or OpenDocument file's XML is scanned for what Pandoc leaves out.
const MAX_SCANNED: u64 = 64 << 20;

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportedDocument {
    pub project: ProjectInfo,
    pub left_out: Vec<LeftOut>,
    // What the person should know of the project made: the engine it compiles with when that isn't pdfLaTeX, and
    // what of its text still needs a font named.
    pub notes: Vec<Message>,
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
    let (engine, notes) = engine(&main);
    let mut left_out = document.left_out;
    left_out.extend(unread(&input));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let project = projects::new_project(service, &stem, |root| {
        fs::write(root.join("main.tex"), &main.text)?;
        for (source, rel) in &figures {
            let to = root.join(paths::rel_key(rel)?);
            fs::create_dir_all(to.parent().unwrap_or(root))?;
            fs::copy(source, to)?;
        }
        if !references.trim().is_empty() {
            fs::write(root.join("references.bib"), &references)?;
        }
        let settings = SettingsPatch {
            engine,
            ..SettingsPatch::default()
        };
        write_settings(&root.join(SETTINGS_FILE), &settings)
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
        notes,
    })
}

/// The engine a main file's project compiles with, when it isn't pdfLaTeX, and what to say of it and of its fonts.
fn engine(main: &write::MainFile) -> (Option<Engine>, Vec<Message>) {
    let (engine, mut notes) = match main.engine {
        write::Engine::Pdflatex => return (None, Vec::new()),
        write::Engine::Xelatex => (Engine::Xelatex, vec![messages::imported_for_xelatex()]),
        write::Engine::Lualatex => (Engine::Lualatex, vec![messages::imported_for_lualatex()]),
    };
    let unspaced = |script: &Script| matches!(script, Script::Han | Script::Kana | Script::Hangul);
    if !main.lacking.iter().all(unspaced) {
        notes.push(messages::imported_font_tried(write::FALLBACK_FONT));
    }
    if main.lacking.iter().any(unspaced) {
        notes.push(messages::imported_font_needed());
    }
    (Some(engine), notes)
}

/// A reference manager's library as BibTeX, and whether its keys are its own: a `.bib` as it is, and a RIS file, an
/// EndNote XML library or CSL JSON through Pandoc, which makes up keys for the first two.
pub(crate) async fn library(
    service: &Service,
    owner: u64,
    path: &Path,
) -> Result<(String, bool), CoreError> {
    if !path.is_absolute() {
        return Err(CoreError::bad_request(messages::not_absolute(
            path.display(),
        )));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let meta = fs::metadata(path).map_err(CoreError::at(path))?;
    let from = match extension(path).as_str() {
        _ if !meta.is_file() => None,
        "bib" => Some("bibtex"),
        "ris" => Some("ris"),
        "xml" => Some("endnotexml"),
        "json" => Some("csljson"),
        _ => None,
    };
    let from = from.ok_or_else(|| CoreError::bad_request(messages::not_a_library(&name)))?;
    if meta.len() > MAX_LIBRARY {
        return Err(CoreError::bad_request(messages::library_too_large(&name)));
    }
    let library = match from {
        "bibtex" => crate::lf(crate::lossy_string(fs::read(path)?)),
        _ => {
            let pandoc = pandoc::found(service).await?;
            let (temp, path_env) = (tempfile::tempdir()?, service.tool_paths().0);
            let write = |to: &str| {
                let mut command = pandoc::command(&pandoc, &path_env);
                command.arg("--sandbox").args(["--from", from, "--to", to]);
                command.arg("--output").arg(temp.path().join(to)).arg(path);
                pandoc::run(&service.processes, Some(owner), command)
            };
            let (bibtex, biblatex) = tokio::try_join!(write("bibtex"), write("biblatex"))?;
            if let Some((_, said)) = [bibtex, biblatex].iter().find(|(code, _)| *code != 0) {
                return Err(pandoc::failed(said));
            }
            let written = |to: &str| fs::read_to_string(temp.path().join(to));
            cite::converted(&written("bibtex")?, &written("biblatex")?)
        }
    };
    if Facts::read(&library, FileKind::Bib)
        .defined
        .citations
        .is_empty()
    {
        return Err(CoreError::bad_request(messages::no_references(&name)));
    }
    Ok((library, matches!(from, "bibtex" | "csljson")))
}

#[derive(Serialize, JsonSchema)]
pub struct ExportedDocument {
    // What Pandoc said it couldn't convert, one line each.
    pub warnings: Vec<String>,
}

/// Converts a project to a Word file through Pandoc, with its citations resolved from its bibliographies, and moves
/// it to `to`, over a file there only if `replace`.
pub(crate) async fn export(
    service: &Service,
    owner: Option<u64>,
    root: &Path,
    main: &str,
    bibliographies: &[String],
    to: &Path,
    replace: bool,
) -> Result<ExportedDocument, CoreError> {
    let pandoc = pandoc::found(service).await?;
    let folder = to.parent().unwrap_or(Path::new("."));
    let (_, temp) = atomic::create_temp(folder).map_err(CoreError::at(to))?;
    // Not sandboxed: the main file's inputs, images and bibliographies are other files, and the Word writer reads
    // Pandoc's own data files.
    let mut command = pandoc::command(&pandoc, &service.tool_paths().0);
    command.current_dir(root);
    command.args(["--from", "latex", "--to", "docx", "--citeproc", "--verbose"]);
    command.arg("--resource-path").arg(root);
    command.arg("--output").arg(&temp);
    for bibliography in bibliographies {
        command.arg("--bibliography").arg(root.join(bibliography));
    }
    command.arg("--").arg(main);
    match pandoc::run(&service.processes, owner, command).await? {
        (0, said) => {
            zipexport::persist(temp, to, replace)?;
            Ok(ExportedDocument {
                warnings: warnings(&said),
            })
        }
        (_, said) => Err(pandoc::failed(&said)),
    }
}

/// Pandoc's warnings, and the commands it skipped other than those that only lay out a page, each once and on one
/// line. A skipped command over several lines is cut to its first.
fn warnings(said: &str) -> Vec<String> {
    let mut warnings: Vec<String> = Vec::new();
    let mut kept = false;
    for line in said.lines() {
        let skipped = line.strip_prefix("[INFO] ");
        let skipped = skipped.filter(|info| info.starts_with("Skipped '\\"));
        if let Some(warning) = line.strip_prefix("[WARNING] ").or(skipped) {
            let command = warning.strip_prefix("Skipped '\\").map(|command| {
                let mut name = command.split(|c: char| !c.is_ascii_alphabetic());
                name.next().unwrap_or_default()
            });
            kept = !command.is_some_and(|command| LAYOUT.split_whitespace().any(|c| c == command));
            if kept {
                warnings.push(warning.to_owned());
            }
        } else if line.starts_with('[') {
            kept = false;
        } else if let Some(warning) = warnings.last_mut().filter(|_| kept) {
            if !warning.starts_with("Skipped") {
                warning.push(' ');
                warning.push_str(line.trim());
            } else if let Some(at) = line.rfind("' at ") {
                warning.push('…');
                warning.push_str(&line[at..]);
            }
        }
    }
    let mut seen = HashSet::new();
    warnings.retain(|warning| seen.insert(warning.clone()));
    warnings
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

    use texlocal_latex::rich::{Block, Document, Inline};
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
    fn a_main_file_written_for_another_engine_sets_it_and_says_which_fonts_are_still_to_name() {
        let noted = |text: &str| {
            let document = Document {
                title: Vec::new(),
                authors: Vec::new(),
                date: Vec::new(),
                r#abstract: Vec::new(),
                blocks: vec![Block::Paragraph(vec![Inline::Text(text.to_owned())])],
                left_out: Vec::new(),
            };
            let (engine, notes) = engine(&write::document(&document, false));
            let notes: Vec<&str> = notes.iter().map(|note| note.id).collect();
            (engine, notes)
        };
        assert_eq!(noted("Café “quoted”"), (None, vec![]));
        assert_eq!(
            noted("Għajn"),
            (Some(Engine::Xelatex), vec!["imported_for_xelatex"])
        );
        assert_eq!(
            noted("Ελληνικά"),
            (
                Some(Engine::Xelatex),
                vec!["imported_for_xelatex", "imported_font_tried"]
            )
        );
        assert_eq!(
            noted("日本語"),
            (
                Some(Engine::Xelatex),
                vec!["imported_for_xelatex", "imported_font_needed"]
            )
        );
        let said = vec![
            "imported_for_lualatex",
            "imported_font_tried",
            "imported_font_needed",
        ];
        assert_eq!(noted("שלום and 한국어"), (Some(Engine::Lualatex), said));
    }

    #[test]
    fn an_images_name_keeps_only_what_includegraphics_takes() {
        assert_eq!(safe("rId21.png"), "rId21.png");
        assert_eq!(safe("my figure (1).png"), "my-figure--1-.png");
        assert_eq!(safe(".hidden.png"), "image.hidden.png");
    }

    #[test]
    fn pandocs_warnings_and_skipped_commands_are_listed_once_each_without_layout() {
        let said = "[INFO] Could not load include file graphicx.sty at main.tex line 2 column 40\n\
                    [INFO] Skipped '\\geometry{margin=1in}' at main.tex line 3 column 22\n\
                    [INFO] Skipped '\\weird{x}' at main.tex line 5 column 9\n\
                    [INFO] Skipped '\\centering' at main.tex line 6 column 29\n\
                    [INFO] Skipped '\\centering' at main.tex line 6 column 29\n\
                    [INFO] Skipped '\\begin{tikzpicture}\n  \\draw (0,0) -- (1,1);\n  \\end{tikzpicture}' at \
                    main.tex line 7 column 20\n\
                    [INFO] Running filter citeproc\n\
                    [WARNING] Citeproc: citation missing not found\n\
                    [WARNING] Could not fetch resource nope.png: replacing image with description\n";
        let expected = [
            "Skipped '\\weird{x}' at main.tex line 5 column 9",
            "Skipped '\\begin{tikzpicture}…' at main.tex line 7 column 20",
            "Citeproc: citation missing not found",
            "Could not fetch resource nope.png: replacing image with description",
        ];
        assert_eq!(warnings(said), expected);
    }
}
