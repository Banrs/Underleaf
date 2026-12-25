mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use base64::Engine;
use common::{Asks, Library, Rig, names, read_json, read_zip, write_zip};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg==";

fn convert(dir: &Path, from: &str, to: &str) {
    let status = Command::new("pandoc")
        .current_dir(dir)
        .args([from, "-o", to])
        .status();
    assert!(status.unwrap().success());
}

/// Puts `body` at the end of a Word file's document, and `comments` in place of its comments.
fn edited(docx: &Path, body: &str, comments: &str) {
    let mut files = read_zip(docx);
    let document = String::from_utf8(files["word/document.xml"].clone()).unwrap();
    let document = document.replacen("<w:sectPr", &format!("{body}<w:sectPr"), 1);
    files.insert("word/document.xml".to_owned(), document.into());
    files.insert("word/comments.xml".to_owned(), comments.into());
    let files: Vec<_> = (files.iter())
        .map(|(name, bytes)| (name.as_str(), bytes))
        .collect();
    write_zip(docx, &files);
}

/// What an import left out, each with how often.
fn left_out(imported: &Value) -> Vec<(&str, u64)> {
    let left_out = imported["leftOut"].as_array().unwrap().iter();
    left_out
        .map(|left| (left["what"]["text"].as_str(), left["count"].as_u64()))
        .map(|(what, count)| (what.unwrap(), count.unwrap()))
        .collect()
}

/// A paragraph citing two references as Zotero does, the second at a page.
const ZOTERO: &str = r#"<w:p><w:r><w:t xml:space="preserve">As shown </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> ADDIN ZOTERO_ITEM CSL_CITATION {&quot;citationID&quot;:&quot;a&quot;,&quot;citationItems&quot;:[{&quot;id&quot;:1,&quot;itemData&quot;:{&quot;id&quot;:1,&quot;type&quot;:&quot;article-journal&quot;,&quot;title&quot;:&quot;Literate Programming&quot;,&quot;container-title&quot;:&quot;The Computer Journal&quot;,&quot;author&quot;:[{&quot;family&quot;:&quot;Knuth&quot;,&quot;given&quot;:&quot;Donald E.&quot;}],&quot;issued&quot;:{&quot;date-parts&quot;:[[&quot;1984&quot;]]}}},{&quot;id&quot;:2,&quot;locator&quot;:&quot;12&quot;,&quot;label&quot;:&quot;page&quot;,&quot;itemData&quot;:{&quot;id&quot;:2,&quot;type&quot;:&quot;book&quot;,&quot;title&quot;:&quot;The TeXbook&quot;,&quot;author&quot;:[{&quot;family&quot;:&quot;Knuth&quot;,&quot;given&quot;:&quot;Donald E.&quot;}],&quot;issued&quot;:{&quot;date-parts&quot;:[[&quot;1986&quot;]]}}}]} </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>(Knuth 1984; Knuth 1986, p. 12)</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>.</w:t></w:r></w:p>"#;

const TRACKED: &str = r#"<w:p><w:r><w:t xml:space="preserve">Kept </w:t></w:r><w:ins w:id="1" w:author="A"><w:r><w:t>inserted</w:t></w:r></w:ins><w:del w:id="2" w:author="A"><w:r><w:delText>deleted</w:delText></w:r></w:del></w:p>"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_word_file_becomes_a_project_with_its_figures_references_left_out_list_and_first_version()
{
    if !common::pandoc() {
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

    let imported = library.call("ImportDocument", json!({ "path": docx }));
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
        ("Page numbers and notes in citations", 1),
        ("Tracked changes, taken as accepted", 2),
        ("Comments", 1),
    ];
    assert_eq!(left_out(&imported), left);
    let versions = fs::read_dir(root.join(".texlocal-history/snapshots")).unwrap();
    let versions: Vec<_> = versions
        .map(|version| fs::read_to_string(version.unwrap().path()).unwrap())
        .collect();
    assert!(versions.len() == 1 && versions[0].contains("\"name\":\"Imported from Report.docx\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn markdowns_references_become_the_bibliography_its_citations_name() {
    if !common::pandoc() {
        return;
    }
    let library = Library::new();
    let markdown = library.path("Notes.md");
    let text = "---\nreferences:\n- id: doe2020\n  type: book\n  title: A Book\n  author:\n  - family: Doe\n    \
                given: Jane\n  issued: 2020\n---\n\nSee @doe2020.\n";
    fs::write(&markdown, text).unwrap();
    let imported = library.call("ImportDocument", json!({ "path": markdown }));
    assert_eq!(left_out(&imported), []);
    let root = library.project_root("Notes");
    let main = fs::read_to_string(root.join("main.tex")).unwrap();
    assert!(main.contains("See \\cite{doe2020}.") && main.contains("\\bibliography{references}"));
    let references = fs::read_to_string(root.join("references.bib")).unwrap();
    assert!(references.starts_with("@book{doe2020,"), "{references}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_document_with_characters_pdflatex_lacks_becomes_a_project_on_an_engine_that_has_them() {
    if !common::pandoc() {
        return;
    }
    let library = Library::new();
    let import = |name: &str, text: &str| {
        let path = library.path(name);
        fs::write(&path, text).unwrap();
        library.call("ImportDocument", json!({ "path": path }))
    };
    let settings = |project: &str| {
        let settings = library.project_root(project).join(".texlocal.json");
        read_json(&settings)
    };

    let imported = import("Plain.md", "Café “quoted” – naïve.\n");
    assert_eq!(imported["notes"], json!([]));
    assert_eq!(settings("Plain")["engine"], "pdflatex");

    let imported = import("Greek.md", "Ελληνικά and Привет.\n");
    let said = ["imported_for_xelatex", "imported_font_tried"];
    assert_eq!(names(&imported["notes"], "id"), said);
    assert_eq!(settings("Greek")["engine"], "xelatex");
    let main = fs::read_to_string(library.project_root("Greek").join("main.tex")).unwrap();
    assert!(
        main.contains("\\usepackage{fontspec}") && !main.contains("fontenc"),
        "{main}"
    );

    let imported = import("Mixed.md", "שלום and 日本語.\n");
    let said = [
        "imported_for_lualatex",
        "imported_font_tried",
        "imported_font_needed",
    ];
    assert_eq!(names(&imported["notes"], "id"), said);
    assert_eq!(settings("Mixed")["engine"], "lualatex");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_isnt_a_document_pandoc_reads_is_refused() {
    let library = Library::new();
    let refuses = |path: Value, kind| {
        library.refuses("ImportDocument", json!({ "path": path }), kind);
    };
    refuses(json!("relative.md"), ErrorKind::Invalid);
    refuses(json!(library.path("missing.docx")), ErrorKind::NotFound);
    let file = |name: &str| {
        let path = library.path(name);
        fs::write(&path, "text").unwrap();
        json!(path)
    };
    refuses(file("main.tex"), ErrorKind::Invalid);
    let found = library.call("CheckPandoc", json!({}));
    assert_eq!(found.is_null(), !common::pandoc());
    if common::pandoc() {
        refuses(file("slides.key"), ErrorKind::Invalid);
        if cfg!(target_os = "linux") {
            refuses(file("old.doc"), ErrorKind::Invalid);
        }
    }
    assert_eq!(library.projects(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_exports_to_word_with_its_citations_resolved_and_what_didnt_convert_listed() {
    if !common::pandoc() {
        return;
    }
    let main = "\\documentclass{article}\n\\begin{document}\n\\section{Intro}\n\
                As \\cite{knuth} says, \\weirdmacro{x}.\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\
                \\end{document}\n";
    let refs = "@book{knuth, title = {The TeXbook}, author = {Knuth, Donald}, year = {1986}}\n";
    let rig = Rig::open(&[("main.tex", main), ("refs.bib", refs)]);
    let to = rig.library.path("P.docx");
    let exported = rig.call("ExportDocx", json!({ "to": to }));
    let skipped = "Skipped '\\weirdmacro{x}' at main.tex line 4 column 37";
    assert_eq!(exported["warnings"], json!([skipped]));
    let document = String::from_utf8(read_zip(&to)["word/document.xml"].clone()).unwrap();
    for part in ["Intro", "Knuth", "The TeXbook"] {
        assert!(document.contains(part), "{part} isn't in the Word file");
    }

    // An agent's export goes only to a new file, at a full path that ends as a Word file's does.
    for (to, kind) in [
        (to, ErrorKind::Conflict),
        ("P.docx".into(), ErrorKind::Invalid),
        (rig.library.path("P.odt"), ErrorKind::Invalid),
    ] {
        rig.agent().refuses("ExportDocx", json!({ "to": to }), kind);
    }
}
