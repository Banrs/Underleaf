mod common;

use std::path::Path;
use std::process::Command;

use common::{Rig, SESSION, templates, wait_until, write};
use serde_json::json;

const ARTICLE: &str = "\\documentclass{article}\n\\begin{document}\n\\section{Intro}\\label{sec:intro}\nA first paragraph of words.\n\nSee section~\\ref{sec:intro} and \\cite{knuth}.\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n";
const REFS: &str = "@book{knuth, author = {Donald Knuth}, title = {The TeXbook}, year = {1984}, publisher = {Addison-Wesley}}\n";

fn log(rig: &Rig, session: u64) -> serde_json::Value {
    rig.section_in(session, "buildLog", |log| log != "")
}

async fn built(files: &[(&str, &str)]) -> (Rig, serde_json::Value) {
    let rig = Rig::open(files).await;
    rig.call("Compile", json!({}));
    rig.event("buildFinished", |_| true);
    let build = rig.section("build", |b| !b["result"].is_null());
    (rig, build)
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX"]
async fn latexmk_builds_a_pdf_with_its_bibliography_and_synctex_goes_from_a_line_to_it_and_back() {
    let (rig, build) = built(&[("main.tex", ARTICLE), ("refs.bib", REFS)]).await;
    let result = &build["result"];
    assert_eq!(result["ok"], true, "{}", log(&rig, SESSION));
    assert_eq!(
        build["issues"],
        json!([]),
        "the reference and citation resolve"
    );
    assert!(Path::new(result["pdf"].as_str().unwrap()).is_file());
    assert!(rig.root().join("build/main.synctex").is_file());
    let forward = rig.call("SynctexForward", json!({ "file": "main.tex", "line": 4 }));
    assert_eq!(forward["page"].as_f64(), Some(1.0));
    let (h, v) = (
        forward["h"].as_f64().unwrap(),
        forward["v"].as_f64().unwrap(),
    );
    let height = forward["height"].as_f64().unwrap_or(0.0);
    let at = json!({ "page": 1, "x": h + 5.0, "y": v - height / 2.0 });
    let back = rig.call("SynctexInverse", at);
    assert_eq!(back["file"], "main.tex");
    assert_eq!(back["line"], 4);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and the classes the templates use"]
async fn a_project_made_from_each_template_builds_as_it_is_made() {
    let rig = Rig::open(&[]).await;
    for (session, (template, _)) in (SESSION + 1..).zip(templates()) {
        let id = rig.library.create(&template, &template).await;
        let open = json!({ "id": id, "autoCompile": false });
        rig.call_to(session, "OpenProject", open);
        rig.call_to(session, "Compile", json!({}));
        let build = rig.section_in(session, "build", |b| !b["result"].is_null());
        let log = || log(&rig, session);
        assert_eq!(build["result"]["ok"], true, "{template}: {}", log());
        let pdf = build["result"]["pdf"].as_str().unwrap();
        assert!(Path::new(pdf).is_file(), "{template}");
        let wrong = |issue: &&serde_json::Value| {
            issue["kind"] == "error" || issue["topic"] == "undefinedReference"
        };
        let wrong: Vec<_> = build["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter(wrong)
            .collect();
        assert!(wrong.is_empty(), "{template}: {wrong:#?}\n{}", log());
        assert_eq!(rig.call_to(session, "CloseProject", json!({})), true);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX"]
async fn a_tex_error_is_on_its_line_and_the_pdf_still_comes() {
    let main = "\\documentclass{article}\n\\begin{document}\nBefore.\n\\undefinedcommand\nAfter.\n\\end{document}\n";
    let (_rig, build) = built(&[("main.tex", main)]).await;
    assert_eq!(build["result"]["ok"], false);
    assert!(
        build["result"]["pdf"].is_string(),
        "a build doesn't stop at the first error"
    );
    let error = &build["issues"][0];
    assert_eq!(
        (error["file"].clone(), error["line"].clone()),
        (json!("main.tex"), json!(4))
    );
}

/// Tagging by `\DocumentMetadata{tagging=on}` came with LaTeX 2025-06-01, so with an older LaTeX this says so and
/// checks nothing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX"]
async fn a_document_with_tagging_switched_on_builds_a_tagged_pdf() {
    // Without object streams the catalog's entry for the structure tree is in the PDF's bytes as they are.
    let main = "\\documentclass{article}\n\\pdfobjcompresslevel=0\n\\begin{document}\n\\section{Intro}\nA paragraph of words.\n\\end{document}\n";
    let has_structure = |pdf: &serde_json::Value| {
        let bytes = std::fs::read(pdf.as_str().unwrap()).unwrap();
        bytes.windows(15).any(|at| at == b"/StructTreeRoot")
    };
    let rig = Rig::open(&[("main.tex", main)]).await;
    let doc = rig.open_document("main.tex");
    rig.call("Compile", json!({}));
    let plain = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(plain["result"]["ok"], true, "{}", log(&rig, SESSION));
    assert!(!has_structure(&plain["result"]["pdf"]));

    let on = rig.call("SetTagging", json!({ "on": true }));
    let edit = &on["edits"]["edits"][0];
    assert_eq!(edit["text"], "\\DocumentMetadata{tagging=on}\n");
    doc.edit(0, 0, edit["text"].as_str().unwrap(), None, false);
    rig.forget();
    rig.call("Compile", json!({}));
    rig.event("buildFinished", |_| true);
    let tagged = rig.section("build", |b| {
        b["compiling"] == false && b["outdated"] == false
    });
    let report = rig.call("TaggingReport", json!({}));
    let problems = report["problems"].as_array().unwrap();
    if let Some(old) = problems.iter().find(|p| p["id"] == "latex_too_old_to_tag") {
        println!("not checked: {}", old["text"].as_str().unwrap());
        return;
    }
    assert_eq!(tagged["result"]["ok"], true, "{}", log(&rig, SESSION));
    assert!(has_structure(&tagged["result"]["pdf"]));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX"]
async fn a_glossary_is_built_with_makeglossaries() {
    let main = "\\documentclass{article}\n\\usepackage{glossaries}\n\\makeglossaries\n\\newglossaryentry{tex}{name={TeX},description={a typesetting system}}\n\\begin{document}\n\\gls{tex} is used here.\n\\printglossaries\n\\end{document}\n";
    let (rig, build) = built(&[("main.tex", main)]).await;
    let result = &build["result"];
    assert_eq!(result["ok"], true, "{}", log(&rig, SESSION));
    assert!(rig.root().join("build/main.gls").is_file());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and todonotes"]
async fn a_project_still_compiles_once_a_comment_is_turned_into_a_todo_note() {
    let main = "\\documentclass{article}\n\\pdfcompresslevel=0\n\\begin{document}\n\\input{part}\n\\end{document}\n";
    let part = "% NOTE(Ada, 2026-12-10): 50% of $x_1$ & more?\nA claim.\n";
    let rig = Rig::open(&[("main.tex", main), ("part.tex", part)]).await;
    let turned = rig.call("CommentAsTodo", json!({ "path": "part.tex", "line": 1 }));
    assert_eq!(turned["addedTo"], "main.tex");
    // The main file is the shown document, so the package is the editor's edit to make.
    let edit = &turned["edits"]["edits"][0];
    let start = edit["start"].as_u64().unwrap() as u32;
    let doc = rig.sessions.document(SESSION, "main.tex").unwrap();
    doc.edit(start, 0, edit["text"].as_str().unwrap(), None, false);
    rig.call("Compile", json!({}));
    rig.event("buildFinished", |_| true);
    let build = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(build["result"]["ok"], true, "{}", log(&rig, SESSION));
    let errors = build["issues"].as_array().unwrap().iter();
    let errors: Vec<_> = errors
        .filter(|issue| issue["severity"] == "error")
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let pdf = std::fs::read(build["result"]["pdf"].as_str().unwrap()).unwrap();
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains("Ada"), "the note's author is on the page");
}

const DOT_PNG: [u8; 69] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 218, 99, 96, 96, 96, 0, 0, 0, 4, 0,
    1, 200, 234, 235, 249, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and import"]
async fn a_submission_copy_of_a_document_that_imports_builds_from_its_own_files_alone() {
    let main = "\\documentclass{article}\n\\usepackage{import}\n\\import{setup/}{preamble}\n\\begin{document}\n\
        \\import{chapters/one/}{text}\n\\subimport{chapters/two/}{text}\n\\end{document}\n";
    let one = "\\typeout{read one}One, in the \\house{} \\cite{knuth}. \\includegraphics[width=1cm]{figs/dot}\n\
        \\subimport{deeper/}{part}\n";
    let two = "\\typeout{read two}Two.\n\\bibliographystyle{plain}\n\\bibliography{refs}\n";
    let rig = Rig::open(&[
        ("main.tex", main),
        ("setup/preamble.tex", "\\usepackage{graphicx,house}\n"),
        (
            "setup/house.sty",
            "\\ProvidesPackage{house}\n\\newcommand\\house{house style}\n",
        ),
        ("chapters/one/text.tex", one),
        (
            "chapters/one/deeper/part.tex",
            "\\typeout{read deeper}Deeper. \\input{more}\n",
        ),
        ("chapters/one/more.tex", "\\typeout{read more}More.\n"),
        ("chapters/two/text.tex", two),
        ("refs.bib", REFS),
    ])
    .await;
    let dot = rig.root().join("chapters/one/figs/dot.png");
    std::fs::create_dir_all(dot.parent().unwrap()).unwrap();
    std::fs::write(dot, DOT_PNG).unwrap();
    rig.call("Compile", json!({}));
    rig.event("buildFinished", |_| true);
    let build = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(build["result"]["ok"], true, "{}", log(&rig, SESSION));

    let dest = rig.library.path("submission.zip");
    let exported = rig.call(
        "ExportSubmission",
        json!({ "dest": dest, "anonymous": false }),
    );
    assert_eq!(exported["warnings"], json!([]));
    let mut files: Vec<&str> = (exported["files"].as_array().unwrap().iter())
        .map(|file| file.as_str().unwrap())
        .collect();
    files.sort();
    let expected = [
        "chapters/one/figs/dot.png",
        "main.bbl",
        "main.tex",
        "refs.bib",
        "setup/house.sty",
    ];
    assert_eq!(files, expected);

    let copy = rig.library.path("copy");
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&dest).unwrap()).unwrap();
    archive.extract(&copy).unwrap();
    let built = Command::new("latexmk")
        .args(["-pdf", "-interaction=nonstopmode", "-halt-on-error"])
        .arg("main.tex")
        .current_dir(&copy)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&std::fs::read(copy.join("main.log")).unwrap()).into_owned();
    assert!(built.status.success(), "{log}");
    for read in ["read one", "read deeper", "read more", "read two"] {
        assert!(log.contains(read), "{read}: {log}");
    }
    assert!(log.contains("<use chapters/one/figs/dot.png>"), "{log}");
    assert!(!log.contains("undefined"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs XeLaTeX and LuaLaTeX with fontspec and babel, and the FreeSerif font"]
async fn a_main_file_written_for_xelatex_or_lualatex_compiles_there_with_its_letters_in_the_pdf() {
    use texlocal_latex::rich::write::{self, Engine};
    use texlocal_latex::rich::{Block, Document, Inline};
    let cases = [
        ("Ελληνικά, Привет and ✓.", Engine::Xelatex, "xelatex"),
        ("שלום עולם and مرحبا بالعالم.", Engine::Lualatex, "lualatex"),
    ];
    for (text, engine, setting) in cases {
        let document = Document {
            title: Vec::new(),
            authors: Vec::new(),
            date: Vec::new(),
            r#abstract: Vec::new(),
            blocks: vec![Block::Paragraph(vec![Inline::Text(text.to_owned())])],
            left_out: Vec::new(),
        };
        let main = write::document(&document, false);
        assert_eq!(main.engine, engine);
        let rig = Rig::open(&[("main.tex", main.text.as_str())]).await;
        rig.call("SetSettings", json!({ "patch": { "engine": setting } }));
        rig.call("Compile", json!({}));
        rig.event("buildFinished", |_| true);
        let build = rig.section("build", |b| !b["result"].is_null());
        assert_eq!(build["result"]["ok"], true, "{}", log(&rig, SESSION));
        let log = std::fs::read(rig.root().join("build/main.log")).unwrap();
        let log = String::from_utf8_lossy(&log);
        assert!(!log.contains("Missing character"), "{log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and latexdiff"]
async fn a_pdf_of_what_changed_since_a_version_marks_what_was_added_and_taken_out() {
    let main = "\\documentclass{article}\n\\pdfcompresslevel=0\n\\begin{document}\n\\input{part}\n\\end{document}\n";
    let rig = Rig::open(&[
        ("paper/main.tex", main),
        ("part.tex", "The first draft of a paragraph.\n"),
    ])
    .await;
    // A build reads inputs from the project's folder, whichever folder the main file is in.
    let main_file = json!({ "patch": { "mainFile": "paper/main.tex" } });
    rig.call("SetSettings", main_file);
    let version = rig.call("SaveVersion", json!({ "name": "Submitted" }));
    write(
        &rig.root(),
        &[("part.tex", "The revised draft of a paragraph.\n")],
    );
    let to = rig.library.path("changes.pdf");
    let made = rig.call("ChangesPdf", json!({ "from": version["id"], "to": to }));
    assert_eq!(made, json!({ "written": true, "issues": [] }));
    // The marked-up source is gone with its temporary folder, but an uncompressed page shows latexdiff's colours:
    // blue for what was added and red for what was taken out.
    let pdf = String::from_utf8_lossy(&std::fs::read(&to).unwrap()).into_owned();
    assert!(
        pdf.contains("0 0 1 rg") && pdf.contains("1 0 0 rg"),
        "marked up"
    );

    write(
        &rig.root(),
        &[("part.tex", "The revised draft, \\undefined.\n")],
    );
    let to = rig.library.path("broken.pdf");
    let made = rig.call("ChangesPdf", json!({ "from": version["id"], "to": to }));
    let issues = &made["issues"];
    assert_eq!(
        (&made["written"], &issues[0]["message"]["id"]),
        (&json!(false), &json!("changes_not_compiled"))
    );
    let error = &issues[1];
    assert!(
        error["message"]["text"]
            .as_str()
            .unwrap()
            .contains("Undefined control sequence")
    );
    assert!(error["file"].is_null() && !to.exists());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and TeXpresso"]
async fn live_preview_writes_pages_as_the_text_changes() {
    let main =
        "\\documentclass{article}\n\\begin{document}\nHello live preview.\n\\end{document}\n";
    let rig = Rig::open(&[("main.tex", main)]).await;
    let doc = rig.open_document("main.tex");
    rig.call("StartLive", json!({}));
    rig.call("LiveView", json!({ "first": 0, "last": 0 }));
    let whole = rig.event("liveDocument", |_| true);
    let first = Path::new(whole["path"].as_str().unwrap());
    let pdf = std::fs::read(first).unwrap();
    let sync = std::fs::read(first.with_extension("synctex")).unwrap();
    rig.forget();
    doc.edit(40, 0, "More words. ", None, false);
    let page = rig.event("livePage", |p| p["page"] == 0);
    assert!(page["pdf"].as_str().unwrap().starts_with("JVBER"), "a PDF");
    let next = rig.event("liveDocument", |p| p["path"] != whole["path"]);
    assert_eq!(std::fs::read(first).unwrap(), pdf);
    assert_eq!(
        std::fs::read(first.with_extension("synctex")).unwrap(),
        sync
    );
    let second = Path::new(next["path"].as_str().unwrap());
    assert!(second.is_file() && second.with_extension("synctex").is_file());
    rig.forget();
    doc.edit(40, 0, "Another change. ", None, false);
    rig.event("liveDocument", |p| p["path"] != next["path"]);
    assert!(second.is_file() && second.with_extension("synctex").is_file());
    // TeXpresso removes the result before last just after it announces the next one.
    wait_until("the first result is removed", || {
        !first.exists() && !first.with_extension("synctex").exists()
    });
    rig.call("StopLive", json!({}));
    rig.section("live", |l| l["phase"] == "stopped");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and TeXpresso"]
async fn forward_sync_follows_the_live_documents_synctex() {
    let main = "\\documentclass{article}\n\\begin{document}\nFirst page.\n\\end{document}\n";
    let rig = Rig::open(&[("main.tex", main)]).await;
    let doc = rig.open_document("main.tex");
    rig.call("StartLive", json!({}));
    rig.call("LiveView", json!({ "first": 0, "last": 0 }));
    rig.event("liveDocument", |_| true);
    let page = |line: u32| {
        let at = json!({ "file": "main.tex", "line": line });
        rig.call("SynctexForward", at)["page"].as_f64()
    };
    assert_eq!(page(3), Some(1.0));
    let end = main.find("\\end").unwrap() as u32;
    doc.edit(end, 0, "\\newpage\nSecond page.\n", None, false);
    rig.event("liveDocument", |e| {
        let second = |r: &serde_json::Value| r["last"].as_u64() >= Some(1);
        e["changed"].as_array().unwrap().iter().any(second)
    });
    assert_eq!(page(5), Some(2.0));
    rig.call("StopLive", json!({}));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and TeXpresso"]
async fn a_main_file_in_a_folder_inputs_from_the_root_in_compile_and_live() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{part}\n\\end{document}\n";
    let part = "A part at the root.\n";
    let rig = Rig::open(&[("sub/main.tex", main), ("part.tex", part)]).await;
    let main_file = json!({ "patch": { "mainFile": "sub/main.tex" } });
    rig.call("SetSettings", main_file);
    rig.call("Compile", json!({}));
    rig.event("buildFinished", |_| true);
    let build = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(build["result"]["ok"], true, "{}", log(&rig, SESSION));
    assert_eq!(build["issues"], json!([]));
    rig.open_document("part.tex");
    rig.forget();
    rig.call("StartLive", json!({}));
    rig.call("LiveView", json!({ "first": 0, "last": 0 }));
    rig.event("liveDocument", |_| true);
    let at = json!({ "file": "part.tex", "line": 1 });
    assert_eq!(rig.call("SynctexForward", at)["page"].as_f64(), Some(1.0));
    rig.call("LiveLog", json!({ "shown": true }));
    let log = rig.section("liveLog", |_| true);
    let log = log.as_str().unwrap();
    assert!(!log.lines().any(|line| line.starts_with("! ")), "{log}");
    rig.call("StopLive", json!({}));
    let stopped = rig.section("live", |l| l["phase"] == "stopped");
    assert_eq!(stopped["failures"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and TeXpresso"]
async fn a_live_edit_to_an_input_after_a_compile_typesets_and_places_its_error() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\input{part}\n\\end{document}\n";
    let part = "A part.\n";
    let (rig, build) = built(&[("main.tex", main), ("part.tex", part)]).await;
    assert_eq!(build["result"]["ok"], true, "{}", log(&rig, SESSION));
    let doc = rig.open_document("part.tex");
    rig.call("StartLive", json!({}));
    rig.call("LiveView", json!({ "first": 0, "last": 0 }));
    rig.event("liveDocument", |_| true);
    doc.edit(part.len() as u32, 0, "\\undefinedcommand\n", None, false);
    let live = rig.section("live", |l| !l["lines"]["part.tex"].is_null());
    assert_eq!(live["lines"]["part.tex"][0]["line"], 2);
    rig.call("StopLive", json!({}));
}

fn first_page(pdf: &str) -> String {
    let text = Command::new("mutool")
        .args(["draw", "-F", "txt", "-o", "-", pdf, "1"])
        .output()
        .unwrap()
        .stdout;
    let words = String::from_utf8_lossy(&text);
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX, TeXpresso and mutool"]
async fn the_live_contents_read_as_the_compiled_ones() {
    let main = "\\documentclass{article}\n\\usepackage{hyperref}\n\\begin{document}\n\\tableofcontents\n\\section{Section 1}\nText.\n\\end{document}\n";
    let (rig, build) = built(&[("main.tex", main)]).await;
    let compiled = first_page(build["result"]["pdf"].as_str().unwrap());
    assert!(compiled.contains("Contents 1 Section 1 1"), "{compiled}");
    rig.open_document("main.tex");
    rig.forget();
    rig.call("StartLive", json!({}));
    rig.call("LiveView", json!({ "first": 0, "last": 0 }));
    rig.event("liveDocument", |e| {
        first_page(e["path"].as_str().unwrap()) == compiled
    });
    rig.call("LiveLog", json!({ "shown": true }));
    let log = rig.section("liveLog", |_| true);
    let log = log.as_str().unwrap();
    assert!(!log.lines().any(|line| line.starts_with("! ")), "{log}");
    rig.call("StopLive", json!({}));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TeX and TeXpresso"]
async fn two_projects_compile_and_preview_at_once() {
    let first =
        "\\documentclass{article}\n\\begin{document}\nThe first project.\n\\end{document}\n";
    let second = "\\documentclass{article}\n\\begin{document}\nThe second project.\n\\newpage\nIts second page.\n\\end{document}\n";
    let rig = Rig::open(&[("main.tex", first)]).await;
    let other = rig.library.create("Q", "blank").await;
    write(&rig.library.project_root(&other), &[("main.tex", second)]);
    let both = [SESSION, 2];
    rig.call_to(
        2,
        "OpenProject",
        json!({ "id": other, "autoCompile": false }),
    );
    for session in both {
        rig.call_to(session, "Compile", json!({}));
    }
    for session in both {
        let build = rig.section_in(session, "build", |b| !b["result"].is_null());
        assert_eq!(build["result"]["ok"], true, "{}", log(&rig, session));
    }
    let page = |session: u64, line: u32| {
        let at = json!({ "file": "main.tex", "line": line });
        rig.call_to(session, "SynctexForward", at)["page"].as_f64()
    };
    assert_eq!(
        [page(2, 5), page(SESSION, 3), page(2, 5)],
        [Some(2.0), Some(1.0), Some(2.0)]
    );
    for session in both {
        rig.call_to(session, "Open", json!({ "path": "main.tex" }));
        rig.call_to(session, "StartLive", json!({}));
        rig.call_to(session, "LiveView", json!({ "first": 0, "last": 0 }));
    }
    for session in both {
        rig.event_in(session, "liveDocument", |_| true);
    }
    rig.forget();
    let doc = rig.sessions.document(SESSION, "main.tex").unwrap();
    doc.edit(
        first.find("\\end").unwrap() as u32,
        0,
        "More words.\n",
        None,
        false,
    );
    let live = rig.event_in(SESSION, "livePage", |p| p["page"] == 0);
    assert!(live["pdf"].as_str().unwrap().starts_with("JVBER"), "a PDF");
    assert_eq!([page(2, 5), page(SESSION, 3)], [Some(2.0), Some(1.0)]);
    for session in both {
        rig.call_to(session, "StopLive", json!({}));
        rig.section_in(session, "live", |l| l["phase"] == "stopped");
    }
}
