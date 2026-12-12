mod common;

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

use base64::Engine;
use common::{Library, Rig};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

/// Whether Pandoc 3.1.6 or later is installed for the tests that run it; they pass without it.
fn pandoc() -> bool {
    let said = Command::new("pandoc").arg("--version").output();
    let said = said.map(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let found = said.is_ok_and(|said| {
        let version = said.split_whitespace().nth(1).unwrap_or_default();
        let parts = version.split('.').map_while(|part| part.parse().ok());
        parts.collect::<Vec<u32>>() >= vec![3, 1, 6]
    });
    if !found {
        eprintln!("Pandoc 3.1.6 or later isn't installed, so this test checks nothing.");
    }
    found
}

fn convert(dir: &Path, from: &str, to: &str) {
    let status = Command::new("pandoc")
        .current_dir(dir)
        .args([from, "-o", to])
        .status();
    assert!(status.unwrap().success());
}

/// Puts `body` at the end of a Word file's document, and `comments` in place of its comments.
fn edited(docx: &Path, body: &str, comments: &str) {
    let mut zip = ZipArchive::new(File::open(docx).unwrap()).unwrap();
    let mut files = Vec::new();
    for at in 0..zip.len() {
        let mut entry = zip.by_index(at).unwrap();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        let name = entry.name().unwrap().into_owned();
        let xml = String::from_utf8_lossy(&bytes);
        match name.as_str() {
            "word/document.xml" => {
                bytes = xml
                    .replacen("<w:sectPr", &format!("{body}<w:sectPr"), 1)
                    .into()
            }
            "word/comments.xml" => bytes = comments.into(),
            _ => {}
        }
        files.push((name, bytes));
    }
    let mut writer = ZipWriter::new(File::create(docx).unwrap());
    for (name, bytes) in files {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap();
}

fn left_out(imported: &Value) -> Vec<(String, u64)> {
    let left_out = imported["leftOut"].as_array().unwrap().iter();
    let each = |left: &Value| {
        (
            left["what"]["text"].as_str().unwrap().to_owned(),
            left["count"].as_u64().unwrap(),
        )
    };
    left_out.map(each).collect()
}

/// A paragraph citing two references as Zotero does, the second at a page.
const ZOTERO: &str = r#"<w:p><w:r><w:t xml:space="preserve">As shown </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> ADDIN ZOTERO_ITEM CSL_CITATION {&quot;citationID&quot;:&quot;a&quot;,&quot;citationItems&quot;:[{&quot;id&quot;:1,&quot;itemData&quot;:{&quot;id&quot;:1,&quot;type&quot;:&quot;article-journal&quot;,&quot;title&quot;:&quot;Literate Programming&quot;,&quot;container-title&quot;:&quot;The Computer Journal&quot;,&quot;author&quot;:[{&quot;family&quot;:&quot;Knuth&quot;,&quot;given&quot;:&quot;Donald E.&quot;}],&quot;issued&quot;:{&quot;date-parts&quot;:[[&quot;1984&quot;]]}}},{&quot;id&quot;:2,&quot;locator&quot;:&quot;12&quot;,&quot;label&quot;:&quot;page&quot;,&quot;itemData&quot;:{&quot;id&quot;:2,&quot;type&quot;:&quot;book&quot;,&quot;title&quot;:&quot;The TeXbook&quot;,&quot;author&quot;:[{&quot;family&quot;:&quot;Knuth&quot;,&quot;given&quot;:&quot;Donald E.&quot;}],&quot;issued&quot;:{&quot;date-parts&quot;:[[&quot;1986&quot;]]}}}]} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>(Knuth 1984; Knuth 1986, p. 12)</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>.</w:t></w:r></w:p>"#;

const TRACKED: &str = r#"<w:p><w:r><w:t xml:space="preserve">Kept </w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>inserted</w:t></w:r></w:ins><w:del w:id="2" w:author="A"><w:r><w:delText>deleted</w:delText></w:r></w:del></w:p>"#;

#[tokio::test]
async fn a_word_file_becomes_a_project_with_its_figures_references_left_out_list_and_first_version()
{
    if !pandoc() {
        return;
    }
    let library = Library::new();
    let dir = library.path("in");
    fs::create_dir(&dir).unwrap();
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    fs::write(dir.join("red.png"), png).unwrap();
    let markdown = "---\ntitle: Report\nauthor: Ann\n---\n\n# Intro\n\nSome *text*[^1] and $x^2$.\n\n\
                    ![A red square](red.png)\n\n[^1]: A note.\n";
    fs::write(dir.join("report.md"), markdown).unwrap();
    convert(&dir, "report.md", "Report.docx");
    let comments =
        r#"<w:comments><w:comment w:id="0" w:author="A"><w:p/></w:comment></w:comments>"#;
    let docx = dir.join("Report.docx");
    edited(&docx, &[ZOTERO, TRACKED].concat(), comments);

    let imported = library
        .call("ImportDocument", json!({ "path": docx }))
        .await;
    assert_eq!(imported["project"]["name"], "Report");
    let root = library.project_root("Report");
    let main = fs::read_to_string(root.join("main.tex")).unwrap();
    for part in [
        "\\title{Report}",
        "\\section{Intro}",
        "Some \\emph{text}\\footnote{A note.}",
        "As shown \\cite{1,2}.",
        "Kept inserted",
        "\\includegraphics{figures/",
        "\\bibliography{references}",
    ] {
        assert!(main.contains(part), "{part} isn't in:\n{main}");
    }
    let references = fs::read_to_string(root.join("references.bib")).unwrap();
    assert!(
        references.contains("@article{1,") && references.contains("@book{2,"),
        "{references}"
    );
    assert_eq!(fs::read_dir(root.join("figures")).unwrap().count(), 1);
    let left = [
        ("Page numbers and notes in citations".to_owned(), 1),
        ("Tracked changes, taken as accepted".to_owned(), 2),
        ("Comments".to_owned(), 1),
    ];
    assert_eq!(left_out(&imported), left);
    let versions = fs::read_dir(root.join(".texlocal-history/snapshots")).unwrap();
    let versions: Vec<_> = versions
        .map(|version| fs::read_to_string(version.unwrap().path()).unwrap())
        .collect();
    assert!(versions.len() == 1 && versions[0].contains("\"name\":\"Imported from Report.docx\""));
}

#[tokio::test]
async fn markdowns_references_become_the_bibliography_its_citations_name() {
    if !pandoc() {
        return;
    }
    let library = Library::new();
    let markdown = library.path("Notes.md");
    let text = "---\nreferences:\n- id: doe2020\n  type: book\n  title: A Book\n  author:\n  - family: Doe\n    \
                given: Jane\n  issued: 2020\n---\n\nSee @doe2020.\n";
    fs::write(&markdown, text).unwrap();
    let imported = library
        .call("ImportDocument", json!({ "path": markdown }))
        .await;
    assert_eq!(left_out(&imported), []);
    let root = library.project_root("Notes");
    let main = fs::read_to_string(root.join("main.tex")).unwrap();
    assert!(main.contains("See \\cite{doe2020}.") && main.contains("\\bibliography{references}"));
    let references = fs::read_to_string(root.join("references.bib")).unwrap();
    assert!(references.starts_with("@book{doe2020,"), "{references}");
}

#[tokio::test]
async fn a_document_with_characters_pdflatex_lacks_becomes_a_project_on_an_engine_that_has_them() {
    if !pandoc() {
        return;
    }
    let library = Library::new();
    let import = |name: &str, text: &str| {
        let path = library.path(name);
        fs::write(&path, text).unwrap();
        library.call("ImportDocument", json!({ "path": path }))
    };
    let settings = |project: &str| {
        let stored = fs::read(library.project_root(project).join(".texlocal.json")).unwrap();
        serde_json::from_slice::<Value>(&stored).unwrap()
    };
    let notes = |imported: &Value| -> Vec<String> {
        let notes = imported["notes"].as_array().unwrap().iter();
        notes
            .map(|note| note["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let imported = import("Plain.md", "Café “quoted” – naïve.\n").await;
    assert!(notes(&imported).is_empty());
    assert_eq!(settings("Plain")["engine"], "pdflatex");

    let imported = import("Greek.md", "Ελληνικά and Привет.\n").await;
    assert_eq!(
        notes(&imported),
        ["imported_for_xelatex", "imported_font_tried"]
    );
    assert_eq!(settings("Greek")["engine"], "xelatex");
    let main = fs::read_to_string(library.project_root("Greek").join("main.tex")).unwrap();
    assert!(
        main.contains("\\usepackage{fontspec}") && !main.contains("fontenc"),
        "{main}"
    );

    let imported = import("Mixed.md", "שלום and 日本語.\n").await;
    let said = [
        "imported_for_lualatex",
        "imported_font_tried",
        "imported_font_needed",
    ];
    assert_eq!(notes(&imported), said);
    assert_eq!(settings("Mixed")["engine"], "lualatex");
}

#[tokio::test]
async fn what_isnt_a_document_pandoc_reads_is_refused() {
    let library = Library::new();
    assert_eq!(
        library
            .refuse("ImportDocument", json!({ "path": "relative.md" }))
            .await,
        ErrorKind::Invalid
    );
    let file = |name: &str| {
        let path = library.path(name);
        fs::write(&path, "text").unwrap();
        json!({ "path": path })
    };
    assert_eq!(
        library.refuse("ImportDocument", file("main.tex")).await,
        ErrorKind::Invalid
    );
    let missing = json!({ "path": library.path("missing.docx") });
    assert_eq!(
        library.refuse("ImportDocument", missing).await,
        ErrorKind::NotFound
    );
    if pandoc() {
        let unknown = file("slides.key");
        assert_eq!(
            library.refuse("ImportDocument", unknown).await,
            ErrorKind::Invalid
        );
        if cfg!(target_os = "linux") {
            assert_eq!(
                library.refuse("ImportDocument", file("old.doc")).await,
                ErrorKind::Invalid
            );
        }
    }
    assert!(library.projects().as_array().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_exports_to_word_with_its_citations_resolved_and_what_didnt_convert_listed() {
    if !pandoc() {
        return;
    }
    let main = "\\documentclass{article}\n\\begin{document}\n\\section{Intro}\n\
                As \\cite{knuth} says, \\weirdmacro{x}.\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\
                \\end{document}\n";
    let refs = "@book{knuth, title = {The TeXbook}, author = {Knuth, Donald}, year = {1986}}\n";
    let rig = Rig::open(&[("main.tex", main), ("refs.bib", refs)]).await;
    let to = rig.library.path("P.docx");
    let exported = rig.call("ExportDocx", json!({ "to": to }));
    let skipped = "Skipped '\\weirdmacro{x}' at main.tex line 4 column 37";
    assert_eq!(exported["warnings"], json!([skipped]));
    let mut zip = ZipArchive::new(File::open(&to).unwrap()).unwrap();
    let mut document = String::new();
    let mut entry = zip.by_name("word/document.xml").unwrap();
    entry.read_to_string(&mut document).unwrap();
    for part in ["Intro", "Knuth", "The TeXbook"] {
        assert!(document.contains(part), "{part} isn't in the Word file");
    }

    assert_eq!(
        rig.refuse("AgentExportDocx", json!({ "to": to })),
        ErrorKind::Conflict
    );
    for to in ["P.docx".into(), rig.library.path("P.odt")] {
        let refused = rig.refuse("AgentExportDocx", json!({ "to": to }));
        assert_eq!(refused, ErrorKind::Invalid);
    }
}
