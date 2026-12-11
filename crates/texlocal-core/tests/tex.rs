mod common;

use std::path::Path;
use std::process::Command;

use common::{Rig, SESSION, wait_until, write};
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
#[ignore = "needs TeX and latexdiff"]
async fn a_pdf_of_what_changed_since_a_version_marks_what_was_added_and_taken_out() {
    let main = "\\documentclass{article}\n\\pdfcompresslevel=0\n\\begin{document}\n\\input{part}\n\\end{document}\n";
    let rig = Rig::open(&[
        ("main.tex", main),
        ("part.tex", "The first draft of a paragraph.\n"),
    ])
    .await;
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
