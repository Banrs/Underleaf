mod common;

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{
    Asks, FakePreview, Library, Rig, SESSION, Trashed, changed_lines, chmod, names, program,
    read_json, read_zip, wait_until, write,
};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;
use texlocal_core::session::{Document, LiveEvent, RunEnd};
use texlocal_latex::syntax::{Source, TextRange};

const MAIN: &str = "\\documentclass{article}\n\\begin{document}\n\\section{Intro}\\label{sec:intro}\nSee \\ref{sec:intro}.\n\\input{ch}\n\\end{document}\n";
const CHAPTER: &str = "\\section{Chapter}\nwords about a cat\n";
const BROKEN: &str =
    "\\documentclass{article}\n\\begin{document}\n\\undefinedcommand\n\\end{document}\n";

const FILES: [(&str, &str); 2] = [("main.tex", MAIN), ("ch.tex", CHAPTER)];

fn project() -> Rig {
    Rig::open(&FILES)
}

/// Puts a folder of `files` in the library where it is and opens it in session 2. The folder and its project's id.
fn thesis(rig: &Rig, files: &[(&str, &str)]) -> (PathBuf, String) {
    let folder = rig.library.path("Thesis");
    write(&folder, files);
    let id = rig.add_folder(&folder)["id"].as_str().unwrap().to_owned();
    rig.open_in(2, &id);
    (folder, id)
}

const LATEXMK: &str = r#"#!/bin/sh
[ "$1" = -version ] && { echo "Latexmk, John Collins, 4 Jan 2026. Version 4.86"; exit 0; }
for arg in "$@"; do
  case "$arg" in -outdir=*) out="${arg#-outdir=}";; ./*) main="${arg#./}";; esac
done
mkdir -p "$out"
: > "$out/${main%.tex}.fdb_latexmk"
stem="${main%.tex}"
if grep -q slowly "$main"; then
  echo partial > "$out/$stem.aux"
  grep -q 'slowly over' "$main" && echo partial > "$out/$stem.pdf"
  sleep 30 &
  echo $! > "$out/child"
  : > "$out/started"
  wait
fi
printf '%s\n' "$@" > "$out/args"
printf '%%PDF-1.4\n' > "$out/$stem.pdf"
line=$(grep -n 'undefinedcommand' "$main" | head -1 | cut -d: -f1)
if [ -n "$line" ]; then
  printf './%s:%s: Undefined control sequence.\nl.%s \\undefinedcommand\n' "$main" "$line" "$line" > "$out/$stem.log"
  exit 12
fi
printf 'Output written on %s.pdf (1 page).\n' "$stem" > "$out/$stem.log"
"#;

fn stub_tex(library: &Library) {
    let tex = library.path("tex");
    fs::create_dir_all(tex.join("texmf-dist")).unwrap();
    let ls_r = "./tex/latex/base:\narticle.cls\nsample2e.tex\n";
    fs::write(tex.join("texmf-dist/ls-R"), ls_r).unwrap();
    program(&tex.join("bin/latexmk"), LATEXMK);
    library.set_app_settings(&json!({ "texDir": tex.join("bin") }));
}

fn zip_names(path: &Path) -> Vec<String> {
    read_zip(path).into_keys().collect()
}

fn zip_text(path: &Path, name: &str) -> String {
    String::from_utf8(read_zip(path)[name].clone()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_sends_every_section_before_its_reply_and_its_number_is_taken() {
    let rig = project();
    let mut said = rig.said();
    assert_eq!(said.pop().as_deref(), Some("reply"));
    let protocol = texlocal_core::protocol::protocol();
    let sections = protocol.outbound["SessionSection"]["oneOf"].as_array();
    let mut every: Vec<&str> = (sections.unwrap().iter())
        .map(|case| case["properties"]["type"]["const"].as_str().unwrap())
        .collect();
    said.sort_unstable();
    every.sort_unstable();
    assert_eq!(said, every);
    let project = rig.section("project", |_| true);
    assert_eq!(project["name"], "P");
    assert_eq!(project["settings"]["mainFile"], "main.tex");
    let tree = rig.section("tree", |_| true);
    assert_eq!(names(&tree, "name"), ["ch.tex", "main.tex"]);
    let documents = rig.section("documents", |_| true);
    assert_eq!(names(&documents, "path"), ["main.tex"]);
    assert_eq!(rig.section("outline", |_| true), Value::Null);
    let open = json!({ "id": rig.id, "autoCompile": false });
    rig.refuses("OpenProject", open, ErrorKind::Conflict);
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_reopens_the_last_open_file_before_its_reply_or_else_the_main_file() {
    for (files, last, open) in [
        (&FILES[..], "ch.tex", Some("ch.tex")),
        (&FILES[..], "gone.tex", Some("main.tex")),
        (&FILES[1..], "gone.tex", None),
    ] {
        let rig = Rig::open_with(files, |library| {
            let ui = json!({ "ui": { "file": last } }).to_string();
            write(&library.path("state"), &[(".ui/P.json", &ui)]);
        });
        let said = rig.said();
        assert_eq!(said.last().map(String::as_str), Some("reply"));
        assert_eq!(said_of(&rig, &["openFile"]), ["openFile"]);
        let documents = rig.section("documents", |_| true);
        assert_eq!(names(&documents, "path"), Vec::from_iter(open));
        assert_eq!(rig.section("openFile", |_| true)["path"].as_str(), open);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_section_is_sent_again_only_when_it_changes() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    rig.section("outline", |o| !o.is_null());
    let engine = rig.section("project", |_| true)["settings"]["engine"].clone();
    rig.forget();
    doc.edit(0, 0, "% more\n", None, false);
    rig.call("Save", json!({ "reporting": true }));
    rig.call("Open", json!({ "path": "ch.tex" }));
    rig.set(json!({ "engine": engine }));
    assert_eq!(rig.said(), ["reply"; 3]);
    rig.forget();
    rig.set(json!({ "engine": "xelatex" }));
    assert_eq!(rig.said(), ["project", "reply"]);
    let unknown = json!({ "patch": { "engine": "word" } });
    rig.refuses("SetSettings", unknown, ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrupt_settings_file_is_reported_at_open_and_left_as_it_is() {
    let rig = Rig::open(&[("main.tex", MAIN), (".texlocal.json", "{ not json")]);
    let project = rig.section("project", |_| true);
    let problem = &project["problem"];
    assert_eq!(problem["id"], "unreadable", "{problem}");
    assert_eq!(problem["args"]["name"], ".texlocal.json");
    assert_eq!(project["settings"]["mainFile"], "main.tex");
    let engine = json!({ "patch": { "engine": "xelatex" } });
    rig.refuses("SetSettings", engine, ErrorKind::Conflict);
    let settings = rig.root().join(".texlocal.json");
    assert_eq!(rig.read(".texlocal.json"), "{ not json");
    fs::write(&settings, r#"{ "engine": "lualatex" }"#).unwrap();
    let fixed = rig.section("project", |p| p["problem"].is_null());
    assert_eq!(fixed["settings"]["engine"], "lualatex");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_lands_in_an_opened_folders_own_file_without_its_ui() {
    let rig = project();
    let own = r#"{"mainFile":"main.tex"}"#;
    let (folder, _) = thesis(&rig, &[("main.tex", MAIN), (".texlocal.json", own)]);
    let set = |patch: Value| (rig.session(2)).call("SetSettings", json!({ "patch": patch }));
    let settings = folder.join(".texlocal.json");
    chmod(&settings, 0o444);
    for on in [true, false] {
        rig.forget();
        set(json!({ "shellEscape": on }));
        let project = rig.section_in(2, "project", |_| true);
        assert_eq!(project["settings"]["shellEscape"], on);
        assert_eq!(fs::read_to_string(&settings).unwrap(), own);
    }
    chmod(&settings, 0o644);
    set(json!({ "engine": "xelatex" }));
    let file = read_json(&settings);
    assert_eq!(file["engine"], "xelatex");
    assert_eq!(file["mainFile"], "main.tex");
    assert!(file["ui"].is_null(), "{file}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_setting_that_landed_is_shown_before_the_grant_that_failed_is_reported() {
    let rig = project();
    let own = r#"{"mainFile":"main.tex"}"#;
    let (_, id) = thesis(&rig, &[FILES[0], FILES[1], (".texlocal.json", own)]);
    let ui = rig.library.service.project(&id).unwrap().ui;
    fs::write(&ui, "{}").unwrap();
    chmod(&ui, 0o444);
    rig.forget();
    let patch = json!({ "patch": { "mainFile": "ch.tex", "shellEscape": true } });
    (rig.session(2)).refuses("SetSettings", patch, ErrorKind::Denied);
    let said = ["project", "reply"];
    assert_eq!(said_of(&rig, &said), said);
    let project = rig.section_in(2, "project", |_| true);
    assert_eq!(project["settings"]["mainFile"], "ch.tex");
    assert_eq!(project["settings"]["shellEscape"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_library_is_pushed_before_the_reply_that_changed_it_and_an_open_project_keeps_its_place()
 {
    let rig = project();
    let app = rig.app();
    rig.section("outline", |o| !o.is_null());
    // Answered after the version kept on opening, whose folder changes the time the project is listed with.
    rig.versions();
    rig.forget();
    app.call("ReloadProjects", json!({}));
    assert_eq!(rig.said(), ["library", "reply"]);
    assert_eq!(names(&rig.listed(|_| true), "id"), ["P"]);
    rig.forget();
    app.call("ReloadProjects", json!({}));
    let rename = json!({ "id": "P", "name": "Q" });
    app.refuses("RenameProject", rename.clone(), ErrorKind::Conflict);
    assert_eq!(rig.said(), ["reply", "reply"]);
    let folder = rig.library.path("Thesis");
    write(&folder, &[("main.tex", MAIN)]);
    let id = rig.add_folder(&folder)["id"].take();
    assert_eq!(rig.said(), ["reply", "reply", "library", "reply"]);
    rig.open_in(2, &id);
    let forget = json!({ "id": id });
    app.refuses("ForgetFolder", forget.clone(), ErrorKind::Conflict);
    assert_eq!(rig.session(2).call("CloseProject", json!({})), true);
    app.call("ForgetFolder", forget);
    rig.listed(|projects| names(projects, "id") == ["P"]);
    assert_eq!(rig.call("CloseProject", json!({})), true);
    rig.forget();
    app.call("RenameProject", rename);
    assert_eq!(rig.said(), ["library", "reply"]);
    assert_eq!(names(&rig.listed(|_| true), "id"), ["Q"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_library_that_cant_be_listed_after_a_change_is_logged_before_the_reply() {
    let rig = project();
    let data = rig.library.path("data");
    rig.section("outline", |o| !o.is_null());
    rig.forget();
    chmod(&data, 0o300);
    let made = json!({ "name": "Q", "template": "blank" });
    let made = rig.app().ask("CreateProject", made);
    chmod(&data, 0o755);
    assert_eq!(made.unwrap()["id"], "Q");
    assert_eq!(rig.said(), ["log", "reply"]);
    let log = rig.find(|e| e["type"] == "log")["value"].take();
    assert_eq!(log["level"], "error");
    let text = log["text"].as_str().unwrap();
    let said = "The projects couldn’t be listed: ";
    assert!(text.starts_with(said), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_find_undefined_labels_and_unclosed_environments() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\ref{nowhere}\n\\begin{itemize}\n\\end{document}\n";
    let rig = Rig::open_with(&[("main.tex", main)], stub_tex);
    let build = rig.section("build", |b| b["issues"].as_array().unwrap().len() == 2);
    let items = &build["issues"];
    assert_eq!(items[0]["kind"], "warning");
    assert_eq!(items[0]["line"], 3);
    assert_eq!(items[1]["kind"], "error");
    assert_eq!(items[1]["line"], 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_outline_follows_inputs() {
    let rig = project();
    let outline = rig.section("outline", |o| !o["tree"][1].is_null());
    assert_eq!(outline["tree"].as_array().unwrap().len(), 2);
    let heading = |key: &str| [0, 1].map(|i| outline["tree"][i]["heading"][key].clone());
    assert_eq!(heading("title"), ["Intro", "Chapter"]);
    assert_eq!(heading("file"), ["main.tex", "ch.tex"]);
    let levels = names(&outline["headingStyles"], "command");
    let chapter = levels.contains(&"chapter".to_owned());
    assert!(!chapter, "an article has no chapters");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sessions_save_at_once() {
    let rig = project();
    let other = rig.library.create("Q", "blank");
    rig.open_in(2, &other);
    for session in [SESSION, 2] {
        (rig.session(session)).call("Open", json!({ "path": "main.tex" }));
        let doc = rig.sessions.document(session, "main.tex").unwrap();
        doc.edit(0, 0, "% both\n", None, false);
    }
    let saves = [SESSION, 2].map(|session| rig.send(session, "Save", json!({ "reporting": true })));
    for save in saves {
        assert_eq!(rig.reply(save).unwrap(), true);
    }
    assert_eq!(rig.read("main.tex"), format!("% both\n{MAIN}"));
    let other = rig.library.project_root(&other).join("main.tex");
    let other = fs::read_to_string(other).unwrap();
    assert!(other.starts_with("% both\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_or_a_folder_in_or_around_it_opens_in_one_session_at_a_time() {
    let rig = project();
    let refused = |session, id: &Value| {
        let open = json!({ "id": id, "autoCompile": false });
        let refused = rig.session(session).refusal("OpenProject", open);
        assert_eq!(refused.kind, ErrorKind::Conflict);
        refused.message
    };
    let id = json!(rig.id);
    assert_eq!(refused(2, &id)["id"], "project_open");
    assert_eq!(rig.call("Open", json!({ "path": "ch.tex" })), "ch.tex");
    assert_eq!(rig.call("CloseProject", json!({})), true);
    rig.open_in(3, &id);
    let main = rig.session(3).call("Open", json!({ "path": "main.tex" }));
    assert_eq!(main, "main.tex");
    let folder = rig.library.path("Papers");
    write(&folder, &[("main.tex", MAIN), ("thesis/main.tex", MAIN)]);
    let [outer, inner] =
        [folder.clone(), folder.join("thesis")].map(|path| rig.add_folder(&path)["id"].take());
    rig.open_in(4, &inner);
    let around = refused(5, &outer);
    assert_eq!(around["id"], "shares_folder");
    assert_eq!(around["args"]["name"], "thesis");
    assert_eq!(rig.session(4).call("CloseProject", json!({})), true);
    rig.open_in(5, &outer);
    assert_eq!(refused(6, &inner)["args"]["name"], "Papers");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_moved_while_open_cannot_open_in_a_second_session() {
    let rig = project();
    let (folder, id) = thesis(&rig, &[("main.tex", MAIN)]);
    let moved = rig.library.path("Thesis moved");
    fs::rename(&folder, &moved).unwrap();
    let reopened = rig.add_folder(&moved);
    assert_eq!(reopened["id"], id);
    let there = fs::canonicalize(&moved).unwrap();
    assert_eq!(reopened["path"], json!(there));

    let open = json!({ "id": id, "autoCompile": false });
    let refused = rig.session(3).refusal("OpenProject", open);
    let expected = (ErrorKind::Conflict, "project_open");
    assert_eq!(refused.kind_and_id(), expected);
    assert_eq!(rig.session(2).call("CloseProject", json!({})), true);
    rig.open_in(4, &id);
}

#[tokio::test(flavor = "multi_thread")]
async fn replies_follow_the_events_sent_before_them() {
    let rig = project();
    let answered_after = |kind: &str, command: &str, args: Value| {
        rig.forget();
        rig.call(command, args);
        assert!(rig.heard(kind), "{command} answered before its {kind}");
    };
    let draft = rig.call("SaveVersion", json!({ "name": "Draft" }));
    fs::remove_file(rig.root().join("main.tex")).unwrap();
    rig.section("tree", |e| !e.to_string().contains("main.tex"));
    answered_after("live", "StartLive", json!({}));
    let restore = json!({ "id": draft["id"], "paths": ["main.tex"] });
    answered_after("tree", "RestoreVersion", restore);
    let main = json!({ "patch": { "mainFile": "ch.tex" } });
    answered_after("project", "SetSettings", main);
    let entry = json!({ "folder": "", "name": "new.tex", "dir": false });
    answered_after("tree", "CreateEntry", entry);
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "mine ", None, false);
    fs::write(rig.root().join("ch.tex"), "theirs\n").unwrap();
    answered_after("documents", "Save", json!({ "reporting": true }));
    let revert = json!({ "path": "ch.tex", "answer": "revert" });
    answered_after("reload", "Resolve", revert);
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_saves_and_ends_the_session() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% last\n", None, false);
    assert_eq!(rig.call("CloseProject", json!({})), true);
    assert!(rig.read("ch.tex").starts_with("% last"));
    rig.refuses("Save", json!({ "reporting": true }), ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_open_file_is_one_at_a_time_and_a_closed_documents_edits_are_refused() {
    let rig = project();
    let ch = rig.open_document("ch.tex");
    rig.forget();
    rig.open_document("main.tex");
    let open = rig.section("openFile", |f| f["path"] == "main.tex");
    assert_eq!(open["kind"], "tex");
    rig.section("documents", |d| names(d, "path") == ["main.tex"]);
    assert!(!ch.editable());
    assert!(ch.edit(0, 0, "late ", None, false).is_none());
    rig.forget();
    write(&rig.root(), &[("fig.png", "x")]);
    assert_eq!(rig.call("Open", json!({ "path": "fig.png" })), "fig.png");
    assert_eq!(rig.section("openFile", |_| true)["kind"], "image");
    assert_eq!(rig.section("documents", |_| true), json!([]));
    rig.forget();
    fs::remove_file(rig.root().join("fig.png")).unwrap();
    rig.section("openFile", Value::is_null);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_that_a_later_one_supersedes_is_dropped() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    rig.forget();
    let (save, opens) = doc.with(|_| {
        let save = rig.send(SESSION, "Save", json!({ "reporting": true }));
        let opens =
            ["ch.tex", "main.tex"].map(|path| rig.send(SESSION, "Open", json!({ "path": path })));
        (save, opens)
    });
    rig.reply(save).unwrap();
    let opened = opens.map(|id| rig.reply(id).unwrap());
    assert_eq!(opened, [Value::Null, json!("main.tex")]);
    assert_eq!(said_of(&rig, &["openFile"]), ["openFile"]);
    assert_eq!(rig.section("openFile", |_| true)["path"], "main.tex");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_not_in_utf8_is_refused() {
    let rig = project();
    fs::write(rig.root().join("latin.tex"), b"caf\xe9").unwrap();
    rig.refuses("Open", json!({ "path": "latin.tex" }), ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_windows_line_ends_is_edited_with_lf_and_saved_with_its_own() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", "one\r\ntwo\r\n")]);
    let doc = rig.open_document("ch.tex");
    assert_eq!(doc.with(|d| d.text()), "one\ntwo\n");
    doc.edit(0, 0, "zero\n", None, false);
    assert_eq!(rig.call("Save", json!({ "reporting": true })), true);
    let saved = rig.read("ch.tex");
    assert_eq!(saved, "zero\r\none\r\ntwo\r\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn search_reads_unsaved_text() {
    let rig = project();
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "a cat\n", None, false);
    let search = |query: &str, whole_word: bool| {
        let asked = json!({ "query": query, "matchCase": false, "wholeWord": whole_word });
        rig.call("Search", asked)
    };
    let found = search("cat", false);
    assert_eq!(names(&found, "file"), ["ch.tex", "main.tex"]);
    assert_eq!(found[1]["hits"][0]["line"], 1);
    assert_eq!(found[1]["hits"][0]["column"], 2);
    assert_eq!(search("ca", true), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_writes_closed_files_and_answers_the_open_documents_edits() {
    let chapter = "😀cat猫cat\r\ncat cat\r\n";
    let rig = Rig::open(&[("main.tex", "cat\n"), ("ch.tex", chapter)]);
    rig.open_document("main.tex");
    let replaced = rig.call("Replace", replace_cat());
    let written = json!([{ "file": "ch.tex", "count": 4 }]);
    assert_eq!(replaced["written"], written);
    assert_eq!(rig.read("ch.tex"), "😀dog猫dog\r\ndog dog\r\n");
    assert_eq!(replaced["edits"]["path"], "main.tex");
    assert_eq!(replaced["edits"]["edits"][0]["text"], "dog");
    assert_eq!(rig.read("main.tex"), "cat\n");
    let changed = since(&rig, &replaced["snapshot"], "ch.tex");
    assert!(changed.contains(&"-cat cat".to_owned()), "{changed:?}");
}

/// The lines of a file that changed since a version.
fn since(rig: &Rig, version: &Value, path: &str) -> Vec<String> {
    let compared = json!({ "id": version, "path": path });
    changed_lines(&rig.call("CompareVersion", compared))
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_a_label_changes_every_reference() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", "\\ref{sec:intro}\n")]);
    rig.open_document("main.tex");
    let rename = |from: &str, to: &str| json!({ "kind": "label", "from": from, "to": to });
    let renamed = rig.call("RenameSymbol", rename("sec:intro", "sec:start"));
    assert_eq!(renamed["edits"]["edits"].as_array().unwrap().len(), 2);
    assert_eq!(rig.read("ch.tex"), "\\ref{sec:start}\n");
    let unknown = rename("nothing", "x");
    rig.refuses("RenameSymbol", unknown, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn open_quickly_finds_files_headings_and_labels() {
    let rig = project();
    rig.section("outline", |o| !o["tree"][1].is_null());
    let found = rig.call("QuickOpen", json!({ "query": "intro" }));
    assert_eq!(names(&found, "kind"), ["heading", "label"]);
    let files = rig.call("QuickOpen", json!({ "query": "" }));
    assert_eq!(names(&files, "title"), ["ch.tex", "main.tex"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn usages_and_quick_help_describe_a_label() {
    let rig = project();
    rig.open_document("main.tex");
    rig.section("outline", |o| !o.is_null());
    let offset = MAIN.find("\\ref{sec").unwrap() + 6;
    let at = json!({ "path": "main.tex", "offset": offset });
    let usages = rig.call("FindUsages", at.clone());
    assert_eq!(usages["name"], "\\label{sec:intro}");
    assert_eq!(usages["groups"][0]["hits"].as_array().unwrap().len(), 2);
    let help = rig.call("LookUp", at);
    assert_eq!(help["title"], "sec:intro");
    assert_eq!(help["kind"], "label");
    assert_eq!(help["place"]["line"], 3);
    assert!(help["shown"].is_null(), "nothing is shown before a compile");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reference_completes_with_the_projects_labels() {
    let main = "\\input{ch}\n\\ref{";
    let rig = Rig::open(&[("main.tex", main), ("ch.tex", "\\label{fig:plot}\n")]);
    let doc = rig.open_document("main.tex");
    wait_until("the label is offered", || {
        let complete = json!({ "caret": main.len(), "explicit": true });
        let answer = doc.with(|d| Source::call(d, "Complete", complete)).unwrap();
        answer["items"][0]["label"] == "fig:plot"
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_entry_is_numbered_past_a_taken_name() {
    let rig = project();
    let entry = |name: &str, dir: bool| json!({ "folder": "", "name": name, "dir": dir });
    for (name, dir, made) in [
        ("untitled.tex", false, "untitled.tex"),
        ("untitled.tex", false, "untitled-2.tex"),
        ("figs", true, "figs"),
        ("figs", true, "figs-2"),
        ("figs/", true, "figs-3"),
    ] {
        assert_eq!(rig.call("CreateEntry", entry(name, dir)), made);
        assert_eq!(rig.root().join(made).is_dir(), dir);
    }
    for name in [".texlocal.json", "../outside.tex"] {
        rig.refuses("CreateEntry", entry(name, false), ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_sends_its_paths_and_the_open_files_sections_before_the_reply() {
    let rig = project();
    rig.open_document("main.tex");
    rig.section("outline", |o| !o.is_null());
    rig.forget();
    let to_thesis = json!({ "from": "main.tex", "to": "thesis.tex" });
    let renamed = rig.call("Rename", to_thesis.clone());
    assert_eq!(renamed["to"], "thesis.tex");
    assert!(rig.root().join("thesis.tex").is_file());
    let said = "renamed documents tree project openFile reply";
    assert_eq!(rig.said().join(" "), said);
    assert_eq!(rig.event("renamed", |_| true), to_thesis);
    let project = rig.section("project", |_| true);
    assert_eq!(project["settings"]["mainFile"], "thesis.tex");
    let documents = rig.section("documents", |_| true);
    assert_eq!(names(&documents, "path"), ["thesis.tex"]);
    assert_eq!(rig.section("openFile", |_| true)["path"], "thesis.tex");
    rig.forget();
    let into_parts = json!({ "from": "ch.tex", "to": "parts/ch.tex" });
    rig.call("Rename", into_parts.clone());
    assert_eq!(rig.event("renamed", |_| true), into_parts);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_saves_the_edits_first_and_one_that_cant_leaves_the_file_where_it_is() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% mine\n", None, false);
    rig.call("Rename", json!({ "from": "ch.tex", "to": "part.tex" }));
    assert_eq!(rig.read("part.tex"), format!("% mine\n{CHAPTER}"));
    doc.edit(0, 0, "% more\n", None, false);
    write(&rig.root(), &[("part.tex", "theirs\n")]);
    asked(&rig, "part.tex", "changed");
    let again = json!({ "from": "part.tex", "to": "again.tex" });
    assert_eq!(rig.call("Rename", again), Value::Null);
    assert!(!rig.root().join("again.tex").exists());
    assert_eq!(rig.read("part.tex"), "theirs\n");
    resolve(&rig, "part.tex", "save");
    assert_eq!(rig.read("part.tex"), format!("% more\n% mine\n{CHAPTER}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_the_open_file_to_another_kind_closes_or_opens_its_document() {
    let rig = project();
    rig.open_document("ch.tex");
    let ch = "ch.tex".to_owned();
    for (from, to, kind, open) in [
        ("ch.tex", "ch.png", "image", vec![]),
        ("ch.png", "ch.tex", "tex", vec![ch]),
    ] {
        rig.forget();
        rig.call("Rename", json!({ "from": from, "to": to }));
        assert_eq!(rig.section("openFile", |_| true)["kind"], kind);
        let documents = rig.section("documents", |_| true);
        assert_eq!(names(&documents, "path"), open);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trashed_file_closes_and_comes_back_but_the_main_file_stays() {
    let rig = project();
    let chapter = rig.open_document("ch.tex");
    chapter.edit(0, 0, "% mine\n", None, false);
    rig.refuses("Trash", json!({ "path": "main.tex" }), ErrorKind::Conflict);
    rig.forget();
    let trashed = rig.call("Trash", json!({ "path": "ch.tex" }));
    let _trashed = Trashed(trashed.as_str().unwrap().into());
    assert!(!rig.root().join("ch.tex").exists());
    rig.section("openFile", |f| f["path"] == "main.tex");
    rig.section("documents", |d| names(d, "path") == ["main.tex"]);
    rig.section("tree", |t| !t.to_string().contains("ch.tex"));
    let back = json!({ "path": "ch.tex", "trashed": trashed });
    rig.call("PutBack", back.clone());
    rig.section("tree", |t| t.to_string().contains("ch.tex"));
    assert_eq!(rig.read("ch.tex"), format!("% mine\n{CHAPTER}"));
    rig.refuses("PutBack", back, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_version_is_listed_compared_and_restored() {
    let rig = project();
    let saved = rig.call("SaveVersion", json!({ "name": "Draft" }));
    assert_eq!(rig.versions()[0]["name"], "Draft");
    write(&rig.root(), &[("ch.tex", "changed\n")]);
    let id = &saved["id"];
    let changed = since(&rig, id, "ch.tex");
    for line in ["-words about a cat", "+changed"] {
        assert!(changed.contains(&line.to_owned()), "{changed:?}");
    }
    rig.call("RestoreVersion", json!({ "id": id, "paths": ["ch.tex"] }));
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    rig.refuses("SaveVersion", json!({ "name": " " }), ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_outside_keeps_the_files_before_and_after_it_as_versions() {
    let rig = project();
    // The session's own saves aren't from outside.
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% typed\n", None, false);
    rig.call("Save", json!({ "reporting": true }));
    std::thread::sleep(Duration::from_millis(600));
    let reasons = rig.reasons();
    assert!(reasons.iter().all(Value::is_null), "{reasons:?}");
    let theirs = [("main.tex", "theirs\n"), ("new.tex", "added\n")];
    write(&rig.root(), &theirs);
    // The state before it is kept, unless the latest version holds it already.
    wait_until("a version after the change", || {
        rig.reasons()[0] == "outside"
    });
    let versions = rig.versions();
    assert_eq!(since(&rig, &versions[1]["id"], "ch.tex"), [""; 0]);
    let changed = names(&versions[0]["changed"], "path");
    assert_eq!(changed, ["main.tex", "new.tex"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_while_the_project_was_closed_is_kept_as_a_version_on_opening() {
    let rig = project();
    rig.call("SaveVersion", json!({ "name": "Draft" }));
    rig.call("CloseProject", json!({}));
    write(&rig.root(), &[("ch.tex", "theirs\n")]);
    rig.open_in(2, &rig.id);
    let reasons = || rig.session(2).reasons();
    wait_until("a version of the change", || reasons().len() >= 2);
    assert_eq!(reasons()[0], "whileClosed");
}

fn replace_cat() -> Value {
    json!({ "query": "cat", "replacement": "dog", "matchCase": false, "wholeWord": false })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_a_snapshot_and_an_export_hold_the_edits_not_yet_saved() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.compose(true);
    let changed_since = |version: &Value| since(&rig, version, "ch.tex");
    doc.edit(0, 0, "% one\n", None, false);
    let draft = rig.call("SaveVersion", json!({ "name": "Draft" }));
    assert_eq!(changed_since(&draft["id"]), [""; 0]);
    doc.edit(0, 0, "% two\n", None, false);
    let replaced = rig.call("Replace", replace_cat());
    assert_eq!(changed_since(&replaced["snapshot"]), [""; 0]);
    doc.edit(0, 0, "% three\n", None, false);
    let dest = rig.library.path("P.zip");
    rig.call("ExportZip", json!({ "dest": dest, "forArxiv": false }));
    let exported = zip_text(&dest, "ch.tex");
    assert_eq!(exported, format!("% three\n% two\n% one\n{CHAPTER}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_version_a_snapshot_or_an_export_is_refused_while_edits_cant_be_saved() {
    let rig = project();
    let dest = rig.library.path("P.zip");
    let all_refused = |kind| {
        for (command, args) in [
            ("SaveVersion", json!({ "name": "Draft" })),
            ("Replace", replace_cat()),
            ("ExportZip", json!({ "dest": dest, "forArxiv": false })),
        ] {
            rig.refuses(command, args, kind);
        }
    };
    let main = rig.root().join("main.tex");
    let doc = rig.open_document("main.tex");
    chmod(&main, 0o444);
    doc.edit(0, 0, "% typed\n", None, false);
    all_refused(ErrorKind::Denied);
    chmod(&main, 0o644);
    fs::write(&main, "theirs\n").unwrap();
    all_refused(ErrorKind::Conflict);
    let mut versions = rig.versions().into_iter();
    assert!(versions.all(|version| version["name"].is_null() && version["reason"].is_null()));
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    assert!(!dest.exists());
    resolve(&rig, "main.tex", "revert");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_cant_be_saved_blocks_closing_until_discarded() {
    let rig = project();
    let main = rig.root().join("main.tex");
    let doc = rig.open_document("main.tex");
    chmod(&main, 0o444);
    doc.edit(0, 0, "% typed\n", None, false);
    rig.refuses("CloseProject", json!({}), ErrorKind::Denied);
    assert_eq!(rig.call("CloseProject", json!({ "discard": true })), true);
    chmod(&main, 0o644);
    assert_eq!(rig.read("main.tex"), MAIN);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_left_open_because_it_couldnt_be_saved_closes_once_it_is() {
    let rig = project();
    let chapter = rig.root().join("ch.tex");
    let doc = rig.open_document("ch.tex");
    chmod(&chapter, 0o444);
    doc.edit(0, 0, "a cat ", None, false);
    rig.open_document("main.tex");
    assert!(doc.editable());
    chmod(&chapter, 0o644);
    rig.forget();
    let replaced = rig.call("Replace", replace_cat());
    assert!(!doc.editable());
    assert!(replaced["edits"].is_null());
    let written = json!([{ "file": "ch.tex", "count": 2 }]);
    assert_eq!(replaced["written"], written);
    let dogs = format!("a dog {}", CHAPTER.replace("cat", "dog"));
    assert_eq!(rig.read("ch.tex"), dogs);
    rig.section("documents", |d| names(d, "path") == ["main.tex"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn replace_all_changes_a_file_reached_by_two_paths_once() {
    let rig = project();
    symlink("ch.tex", rig.root().join("link.tex")).unwrap();
    let mut cats = replace_cat();
    cats["replacement"] = json!("cats");
    let replaced = rig.call("Replace", cats);
    assert_eq!(replaced["written"].as_array().unwrap().len(), 1);
    assert_eq!(rig.read("ch.tex"), CHAPTER.replace("cat", "cats"));
}

#[tokio::test(flavor = "multi_thread")]
async fn shell_escape_in_a_projects_own_settings_is_not_granted() {
    let granting = (".texlocal.json", r#"{"shellEscape": true}"#);
    let rig = Rig::open(&[("main.tex", MAIN), granting]);
    let project = rig.section("project", |_| true);
    assert_eq!(project["settings"]["shellEscape"], false);
}

fn asked(rig: &Rig, path: &str, kind: &str) {
    let asking =
        |doc: &Value| doc["path"] == path && doc["asking"] == true && doc["conflict"] == kind;
    rig.section("documents", |d| d.as_array().unwrap().iter().any(asking));
}

fn take_reload(rig: &Rig, doc: &Document) {
    let version = doc.version();
    let reload = rig.event("reload", |reload| reload["version"] == version);
    assert!(common::apply(doc, &reload["edits"][0]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_on_disk_is_taken_by_the_editor_into_a_document_without_edits_which_stays_saved() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    for theirs in ["theirs\n", "theirs again\n"] {
        replaced_on_disk(&rig, &rig.root().join("ch.tex"), theirs);
        take_reload(&rig, &doc);
        assert_eq!(doc.with(|d| d.text()), theirs);
    }
    assert_eq!(rig.call("CloseProject", json!({})), true);
    assert_eq!(rig.read("ch.tex"), "theirs again\n");
}

/// Puts another file in the place of one, as an editor that saves safely does.
fn replaced_on_disk(rig: &Rig, path: &Path, text: &str) {
    let written = rig.library.path("written");
    fs::write(&written, text).unwrap();
    fs::rename(written, path).unwrap();
}

fn resolve(rig: &Rig, path: &str, answer: &str) {
    rig.call("Resolve", json!({ "path": path, "answer": answer }));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_made_before_a_reload_is_taken_refuses_it_and_a_later_removal_keeps_its_conflict() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    let path = rig.root().join("ch.tex");
    fs::write(&path, "external\n").unwrap();
    rig.event("reload", |reload| reload["version"] == 0);
    doc.edit(0, 0, "accepted ", None, false);
    asked(&rig, "ch.tex", "changed");
    assert_eq!(rig.call("Save", json!({ "reporting": true })), false);
    assert_eq!(rig.read("ch.tex"), "external\n");
    resolve(&rig, "ch.tex", "cancel");
    fs::remove_file(&path).unwrap();
    asked(&rig, "ch.tex", "gone");
    resolve(&rig, "ch.tex", "cancel");
    rig.forget();
    doc.edit(0, 0, "more ", None, false);
    assert_eq!(rig.call("Save", json!({ "reporting": true })), false);
    asked(&rig, "ch.tex", "gone");
    assert!(!path.exists());
    resolve(&rig, "ch.tex", "save");
    assert_eq!(rig.read("ch.tex"), format!("more accepted {CHAPTER}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_on_disk_under_edits_is_asked_about_and_held_until_the_edits_or_the_disks_text_win()
 {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "mine ", None, false);
    fs::write(rig.root().join("ch.tex"), "theirs\n").unwrap();
    asked(&rig, "ch.tex", "changed");
    assert_eq!(rig.call("CloseProject", json!({})), false);
    resolve(&rig, "ch.tex", "cancel");
    rig.section("documents", |d| {
        d[0]["conflict"] == "changed" && d[0]["asking"] == false
    });
    resolve(&rig, "ch.tex", "save");
    assert_eq!(rig.read("ch.tex"), format!("mine {CHAPTER}"));
    rig.forget();
    doc.edit(0, 0, "more ", None, false);
    fs::write(rig.root().join("ch.tex"), "theirs again\n").unwrap();
    asked(&rig, "ch.tex", "changed");
    resolve(&rig, "ch.tex", "revert");
    take_reload(&rig, &doc);
    assert_eq!(doc.with(|d| d.text()), "theirs again\n");
    assert_eq!(rig.call("CloseProject", json!({})), true);
}

#[tokio::test(flavor = "multi_thread")]
async fn revert_for_a_document_no_longer_shown_gives_it_and_live_preview_the_disks_text() {
    let (rig, preview) = Rig::previewing(&FILES, |_| {});
    rig.call("StartLive", json!({}));
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "mine ", None, false);
    fs::write(rig.root().join("ch.tex"), "theirs\r\n").unwrap();
    asked(&rig, "ch.tex", "changed");
    std::thread::sleep(Duration::from_millis(300));
    resolve(&rig, "ch.tex", "cancel");
    rig.forget();
    rig.open_document("main.tex");
    asked(&rig, "ch.tex", "changed");
    resolve(&rig, "ch.tex", "revert");
    wait_until("Live Preview takes the disk's text", || {
        preview.text("ch.tex").as_deref() == Some("theirs\n")
    });
    let doc = rig.open_document("ch.tex");
    assert_eq!(doc.with(|d| d.text()), "theirs\n");
    doc.edit(0, 0, "later ", None, false);
    assert_eq!(rig.call("Save", json!({ "reporting": true })), true);
    assert_eq!(rig.read("ch.tex"), "later theirs\r\n");

    // One closed before the editor took the disk's text does too.
    rig.forget();
    doc.edit(0, 0, "mine ", None, false);
    fs::write(rig.root().join("ch.tex"), "theirs again\n").unwrap();
    asked(&rig, "ch.tex", "changed");
    std::thread::sleep(Duration::from_millis(300));
    resolve(&rig, "ch.tex", "revert");
    rig.open_document("main.tex");
    wait_until("Live Preview takes the disk's text again", || {
        preview.text("ch.tex").as_deref() == Some("theirs again\n")
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_files_reach_the_tree_which_marks_the_main_file_and_hides_dotfiles() {
    let rig = project();
    write(&rig.root(), &[(".latexmkrc", ""), ("new.tex", "x")]);
    let tree = rig.section("tree", |e| e.to_string().contains("new.tex"));
    assert_eq!(names(&tree, "name"), ["ch.tex", "main.tex", "new.tex"]);
    assert_eq!(tree[1]["main"], true);
    assert_eq!(tree[1]["kind"], "tex");
    write(&rig.root(), &[("ch.tex", "y")]);
    let chapter = json!("ch.tex");
    rig.event("filesChanged", |e| e.as_array().unwrap().contains(&chapter));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_imported_into_the_tree_and_a_name_taken_is_asked_about() {
    let rig = project();
    let image = rig.library.path("plot.png");
    fs::write(&image, "png").unwrap();
    let mut args = json!({ "dir": "figs", "paths": [image] });
    rig.forget();
    assert_eq!(rig.call("ImportFiles", args.clone())["existing"], json!([]));
    assert_eq!(rig.read("figs/plot.png"), "png");
    assert!(rig.heard("tree"));
    let second = rig.call("ImportFiles", args.clone());
    let taken = json!([{ "path": "plot.png", "keepBoth": "plot-2.png" }]);
    assert_eq!(second["existing"], taken);
    args["conflict"] = json!("keepBoth");
    rig.call("ImportFiles", args);
    assert!(rig.root().join("figs/plot-2.png").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_cannot_replace_the_main_file_with_a_folder() {
    let rig = project();
    let incoming = rig.library.path("Incoming");
    let files = [("unrelated.txt", "notes"), ("main.tex/note.txt", "text")];
    write(&incoming, &files);
    let paths = ["unrelated.txt", "main.tex"].map(|path| incoming.join(path));
    let mut args = json!({ "dir": "", "paths": paths });
    let preview = rig.call("ImportFiles", args.clone());
    assert_eq!(names(&preview["existing"], "path"), ["main.tex"]);
    args["conflict"] = json!("replace");
    rig.refuses("ImportFiles", args, ErrorKind::Conflict);
    assert_eq!(rig.read("main.tex"), MAIN);
    assert!(!rig.root().join("unrelated.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_holds_the_sources_and_opens_as_a_new_project() {
    let left_out = [("build/main.pdf", "pdf"), (".git/HEAD", "x")];
    let rig = Rig::open(&[&FILES[..], &left_out].concat());
    let export = |dest: &Path| {
        rig.call("ExportZip", json!({ "dest": dest, "forArxiv": false }));
        assert_eq!(zip_names(dest), ["ch.tex", "main.tex"]);
    };
    let dest = rig.library.path("Shared.zip");
    export(&dest);
    let opened = rig.library.call("OpenPath", json!({ "path": dest }));
    assert_eq!(opened["project"]["name"], "Shared");
    assert!(rig.library.project_root("Shared").join("ch.tex").is_file());

    // One written into the project, by its own path or a link's, leaves itself out the next time.
    let alias = rig.library.path("Alias");
    symlink(rig.root(), &alias).unwrap();
    for folder in [rig.root(), alias] {
        let inside = folder.join("Shared.zip");
        export(&inside);
        export(&inside);
        fs::remove_file(inside).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_arxiv_export_adds_its_readme_and_refuses_lualatex() {
    let rig = project();
    let dest = rig.library.path("arxiv.zip");
    let export = json!({ "dest": dest, "forArxiv": true });
    rig.call("ExportZip", export.clone());
    assert!(zip_names(&dest).contains(&"00README.json".to_owned()));
    rig.set(json!({ "engine": "lualatex" }));
    rig.refuses("ExportZip", export, ErrorKind::Conflict);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_arxiv_export_leaves_out_comment_threads_and_keeps_other_comments() {
    let main = "% NOTE(Ada, 2026-12-10): Cite more?\r\n% REPLY(Ben, 2026-12-11): No.\r\n\\documentclass{article}\r\n% plain\r\n% TODO: end\r\n";
    let rig = Rig::open(&[("main.tex", main)]);
    let dest = rig.library.path("arxiv.zip");
    rig.call("ExportZip", json!({ "dest": dest, "forArxiv": true }));
    let exported = zip_text(&dest, "main.tex");
    assert_eq!(exported, "\\documentclass{article}\r\n% plain\r\n");
    assert_eq!(rig.read("main.tex"), main);
}

/// What an exported copy gives away, as "file:line id".
fn findings(exported: &Value) -> Vec<String> {
    let findings = exported["findings"].as_array().unwrap().iter();
    let finding = |found: &Value| {
        let [file, id] = [&found["file"], &found["message"]["id"]].map(|value| value.as_str());
        format!("{}:{} {}", file.unwrap(), found["line"], id.unwrap())
    };
    findings.map(finding).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submission_holds_the_flattened_main_file_without_comments_its_bbl_and_only_the_files_it_uses()
 {
    let main = "\\documentclass{article}\n% a comment\n\\usepackage{macros}\n\\graphicspath{{figures/}}\n\\author{Ada}\n\\begin{document}\n\\input{intro} % read in\n\\includegraphics{plot}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n";
    let bbl = "\\begin{thebibliography}{1}\n\\end{thebibliography}\n";
    let rig = Rig::open(&[
        ("main.tex", main),
        ("intro.tex", "\\section*{Acknowledgements}\n"),
        ("macros.sty", ""),
        ("figures/plot.png", "png"),
        ("figures/unused.png", "png"),
        ("refs.bib", ""),
        ("notes.txt", ""),
        ("build/main.bbl", bbl),
    ]);
    let dest = rig.library.path("submission.zip");
    let export = |anonymous: bool| {
        let args = json!({ "dest": dest, "anonymous": anonymous });
        rig.call("ExportSubmission", args)
    };
    let exported = export(true);
    let expected = [
        "figures/plot.png",
        "macros.sty",
        "main.bbl",
        "main.tex",
        "refs.bib",
    ];
    assert_eq!(zip_names(&dest), expected);
    assert_eq!(exported["warnings"], json!([]));
    let found = ["main.tex:5 authors_named", "intro.tex:1 acknowledgements"];
    assert_eq!(findings(&exported), found);
    let text = zip_text(&dest, "main.tex");
    assert!(!text.contains('%') && !text.contains("\\input"), "{text}");
    assert!(text.contains("\\section*{Acknowledgements}"));

    fs::remove_file(rig.root().join("build/main.bbl")).unwrap();
    let exported = export(false);
    assert_eq!(exported["warnings"][0]["id"], "no_bbl");
    assert_eq!(exported["findings"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_anonymous_submission_lists_what_its_bbl_and_the_text_files_it_takes_as_they_are_give_away()
 {
    let main = "\\documentclass{article}\n\\usepackage{macros}\n\\begin{document}\n\\includegraphics{plot}\n\
                \\bibliography{refs}\n\\end{document}\n";
    let macros = "\\def\\thanks{}\n% \\hypersetup{pdfauthor={Ada Lovelace}}\n";
    let refs = "@misc{notes,\n  file = {/Users/ada/Zotero/notes.pdf}\n}\n";
    let rig = Rig::open(&[
        ("main.tex", main),
        ("macros.sty", macros),
        ("plot.pdf", "/home/ada/plot.pdf"),
        ("refs.bib", refs),
        ("build/main.bbl", "\\verb /home/ada/Zotero/notes.pdf\n"),
    ]);
    let dest = rig.library.path("submission.zip");
    let export = json!({ "dest": dest, "anonymous": true });
    let expected = [
        "macros.sty:2 pdf_author",
        "refs.bib:2 home_folder",
        "main.bbl:1 home_folder",
    ];
    assert_eq!(findings(&rig.call("ExportSubmission", export)), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn ui_state_is_written_to_the_state_folder_before_the_close_and_never_to_the_library() {
    let rig = project();
    let settings = rig.root().join(".texlocal.json");
    let modified = || fs::metadata(&settings).unwrap().modified().unwrap();
    let before = (fs::read(&settings).unwrap(), modified());
    let zoom = json!({ "type": "scale", "value": 1.5 });
    let shown = json!({ "page": 3, "x": 0.0, "y": 612.5 });
    let place = json!({ "file": "ch.tex", "line": 12, "zoom": zoom, "pdfPlace": shown });
    for patch in [
        json!({ "place": place }),
        json!({ "expandedFolders": ["figs"] }),
        json!({ "foldedHeadings": ["main.tex\tIntro"] }),
    ] {
        rig.send(SESSION, "SetUiState", json!({ "patch": patch }));
    }
    assert_eq!(rig.call("CloseProject", json!({})), true);
    assert!((fs::read(&settings).unwrap(), modified()) == before);
    assert!(!rig.library.path("data/.ui").exists());
    let ui = &read_json(&rig.library.path("state/.ui/P.json"))["ui"];
    assert_eq!(ui["file"], "ch.tex");
    assert_eq!(ui["line"], 12);
    assert_eq!(ui["zoom"], 1.5);
    assert_eq!(ui["expandedFolders"], json!(["figs"]));
    assert_eq!(ui["foldedHeadings"], json!(["main.tex\tIntro"]));
    assert_eq!(rig.open_in(2, &rig.id)["pdfPlace"], shown);
}

fn place_and_grant(rig: &Rig) {
    let place = json!({ "patch": { "place": { "file": "ch.tex" } } });
    rig.set(json!({ "shellEscape": true }));
    rig.call("SetUiState", place);
}

/// Opens a project in session 2, where `place_and_grant` left it. Whether it has the grant too.
fn opens_at_its_place(rig: &Rig, id: &str) -> bool {
    rig.open_in(2, &id);
    assert_eq!(rig.section_in(2, "openFile", |_| true)["path"], "ch.tex");
    rig.section_in(2, "project", |_| true)["settings"]["shellEscape"] == true
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_project_keeps_its_place_and_grant() {
    let rig = project();
    place_and_grant(&rig);
    rig.call("CloseProject", json!({}));
    let rename = json!({ "id": "P", "name": "Q" });
    assert_eq!(rig.app().call("RenameProject", rename)["id"], "Q");
    assert!(!rig.library.path("state/.ui/P.json").exists());
    assert!(opens_at_its_place(&rig, "Q"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_trashed_project_comes_back_with_its_place_and_grant_but_not_while_open() {
    let rig = project();
    let app = rig.app();
    place_and_grant(&rig);
    let trash = json!({ "id": "P" });
    app.refuses("TrashProject", trash.clone(), ErrorKind::Conflict);
    rig.call("CloseProject", json!({}));
    let trashed = app.call("TrashProject", trash);
    let _trashed = Trashed(trashed.as_str().unwrap().into());
    rig.listed(|projects| projects.as_array().unwrap().is_empty());
    app.call("ReloadProjects", json!({}));
    rig.forget();
    let back = json!({ "id": "P", "trashed": trashed });
    app.call("PutBackProject", back);
    rig.listed(|projects| names(projects, "id") == ["P"]);
    assert!(opens_at_its_place(&rig, "P"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_keeps_the_place_not_the_grant_and_a_new_project_at_a_gone_name_starts_afresh() {
    let rig = project();
    let app = rig.app();
    place_and_grant(&rig);
    let copy = json!({ "id": "P", "name": "P copy" });
    assert_eq!(app.call("DuplicateProject", copy)["id"], "P copy");
    assert!(!opens_at_its_place(&rig, "P copy"));
    let copied = rig.library.path("state/.ui/P copy.json");
    assert!(read_json(&copied)["shellEscapeFor"].is_null());
    rig.session(2).call("CloseProject", json!({}));
    fs::remove_dir_all(rig.library.path("data/P copy")).unwrap();
    app.call("ReloadProjects", json!({}));
    assert!(copied.exists());
    let made = json!({ "name": "P copy", "template": "blank" });
    app.call("CreateProject", made);
    assert!(!copied.exists() && rig.library.path("state/.ui/P.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forward_match_reads_the_open_documents_text() {
    let rig = Rig::open(&[("main.tex", "the \\emph{world} turns\n")]);
    let pages = json!([{ "page": 3, "text": "the world and the world turns", "near": [] }]);
    let at = |line| json!({ "file": "main.tex", "line": line, "column": 11, "pages": pages });
    let hit = json!({ "page": 3, "start": 18, "end": 23 });
    assert_eq!(rig.call("SynctexMatch", at(1)), hit);
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "\\section{Intro}\n", None, false);
    assert_eq!(rig.call("SynctexMatch", at(2)), hit);
    let unbuilt = json!({ "file": "main.tex", "line": 2 });
    rig.refuses("SynctexForward", unbuilt, ErrorKind::NotFound);
}

fn said_of(rig: &Rig, kinds: &[&str]) -> Vec<String> {
    let said = rig.said().into_iter();
    said.filter(|kind| kinds.contains(&kind.as_str())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_sends_its_sections_and_its_log_before_it_finishes_and_its_pdf_follows_main() {
    let rig = Rig::open_with(&FILES, stub_tex);
    rig.section("outline", |o| !o.is_null());
    rig.forget();
    let build = rig.build();
    let said = "build reply build buildLog shownPdf buildFinished";
    assert_eq!(rig.said().join(" "), said);
    assert_eq!(build["result"]["ok"], true);
    assert_eq!(build["result"].get("log"), None);
    assert_eq!(build["issues"], json!([]));
    let log = rig.section("buildLog", |_| true);
    assert!(log.as_str().unwrap().contains("Output written on main.pdf"));
    let pdf = rig.section("shownPdf", |_| true);
    assert_eq!(pdf["version"], 1);
    assert_eq!(pdf["live"], false);
    let path = pdf["path"].clone();
    assert!(path.as_str().unwrap().ends_with("build/main.pdf"));
    let main_file = |main: &str| {
        rig.forget();
        rig.set(json!({ "mainFile": main }));
        rig.section("shownPdf", |_| true)["path"].take()
    };
    assert_eq!(main_file("ch.tex"), Value::Null);
    let build = rig.section("build", |_| true);
    assert_eq!(build["result"], Value::Null);
    assert_eq!(build["pages"], Value::Null);
    assert_eq!(main_file("main.tex"), path);
    assert!(rig.root().join("build/main.fdb_latexmk").exists());
    rig.build();
    rig.forget();
    rig.call("Clean", json!({}));
    assert_eq!(rig.said(), ["build", "buildLog", "shownPdf", "reply"]);
    assert_eq!(rig.section("build", |_| true)["result"], Value::Null);
    assert_eq!(rig.section("buildLog", |_| true), "");
    assert!(!rig.root().join("build").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_main_change_rejects_a_late_success_from_the_previous_target() {
    let rig = Rig::open_with(&[FILES[0], FILES[1], ("build/ch.pdf", "pdf")], |library| {
        stub_tex(library);
        let started = LATEXMK.split_once("line=$(grep").unwrap().0;
        let waits = r#"mkfifo "$out/$stem.log"
echo $$ > "$out/$stem.pid"
echo "./$main:3: Undefined control sequence."
"#;
        let latexmk = [started, waits].concat();
        program(&library.path("tex/bin/latexmk"), &latexmk);
    });
    let build = rig.root().join("build");
    let compiler_ended = |pid: &str| {
        let pid = build.join(pid);
        wait_until("the compiler exits before its log is read", || {
            pid.exists() && !alive(&pid)
        });
    };
    // The log is a pipe: the build reads it once something has opened it to write.
    let end_log = |log: &str| {
        let log = fs::OpenOptions::new().write(true).open(build.join(log));
        drop(log.unwrap());
    };
    rig.section("outline", |o| !o.is_null());
    rig.call("Compile", json!({}));
    compiler_ended("main.pid");
    rig.forget();
    rig.set(json!({ "mainFile": "ch.tex" }));
    let pdf = rig.section("shownPdf", |_| true);
    end_log("main.log");
    let finished = rig.event("buildFinished", |_| true);
    let said = said_of(&rig, &["build", "buildLog", "shownPdf"]);
    compiler_ended("ch.pid");
    rig.forget();
    end_log("ch.log");
    assert_eq!(rig.event("buildFinished", |_| true)["announce"], true);
    assert!(pdf["path"].as_str().unwrap().ends_with("build/ch.pdf"));
    assert_eq!(finished["announce"], false);
    assert_eq!(said, ["shownPdf"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_builds_error_is_listed_and_marks_its_line_in_one_section() {
    let rig = Rig::open_with(&[("main.tex", BROKEN)], stub_tex);
    let doc = rig.open_document("main.tex");
    rig.forget();
    let build = rig.build();
    let kinds = ["build", "shownPdf", "buildFinished", "reply"];
    let said = ["build", "reply", "build", "shownPdf", "buildFinished"];
    assert_eq!(said_of(&rig, &kinds), said);
    assert_eq!(build["result"]["ok"], false);
    assert!(!rig.root().join("build/main.fdb_latexmk").exists());
    assert_eq!(build["issues"][0]["file"], "main.tex");
    assert_eq!(build["issues"][0]["line"], 3);
    let line = &build["lines"]["main.tex"][0];
    assert_eq!(line["line"], 3);
    assert_eq!(line["error"], true);
    assert_eq!(line["index"], 0);
    rig.forget();
    doc.edit(0, 0, "% more\n", None, false);
    let edited = rig.section("build", |_| true);
    assert_eq!(edited["outdated"], true);
    assert_eq!(edited["lines"], json!({}));
}

const UNDEFINED: &str = "./main.tex:3: Undefined control sequence.\nl.3 \\undefinedcommand\n";

/// Live Preview running on `files` with a log that says `log`, beside the document of the first of them.
fn live(files: &[(&str, &str)], log: &str) -> (Rig, Arc<FakePreview>, Document) {
    let (rig, preview) = Rig::previewing(files, |_| {});
    let doc = rig.open_document(files[0].0);
    rig.call("StartLive", json!({}));
    *preview.log.lock().unwrap() = log.to_owned();
    (rig, preview, doc)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_overflowing_edit_range_keeps_an_earlier_live_issue() {
    let (rig, preview, doc) = live(&[("main.tex", BROKEN)], UNDEFINED);
    preview.typeset(Path::new("live.pdf"), 1, preview.revision());
    rig.section("live", |l| l["lines"]["main.tex"][0]["line"] == 3);
    rig.forget();
    doc.edit(u32::MAX, 1, "", None, false);
    doc.edit(0, 0, "% more\n", None, false);
    rig.call("LiveLog", json!({ "shown": true }));
    let live = rig.section("live", |_| true);
    assert_eq!(live["lines"]["main.tex"][0]["line"], 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn live_pages_show_the_live_pdf_and_its_errors_mark_their_lines() {
    let (rig, preview, doc) = live(&[("main.tex", BROKEN)], UNDEFINED);
    rig.forget();
    preview.typeset(Path::new("live.pdf"), 1, preview.revision());
    let pdf = "JVBERi0=".into();
    preview.send(LiveEvent::Page { page: 0, pdf });
    let live = rig.section("live", |l| !l["lines"]["main.tex"].is_null());
    assert_eq!(live["lines"]["main.tex"][0]["line"], 3);
    let kinds = ["shownPdf", "liveDocument", "livePage", "live"];
    assert_eq!(said_of(&rig, &kinds), kinds);
    assert_eq!(rig.section("shownPdf", |_| true)["live"], true);
    doc.edit(0, 0, "% more\n", None, false);
    rig.section("live", |l| l["lines"]["main.tex"][0]["line"] == 4);
    rig.forget();
    rig.call("StopLive", json!({}));
    assert!(!preview.running());
    let kinds = ["live", "shownPdf", "reply"];
    assert_eq!(said_of(&rig, &kinds), kinds);
    assert_eq!(rig.section("shownPdf", |_| true)["live"], false);
    let stopped = rig.section("live", |l| l["phase"] == "stopped");
    assert_eq!(stopped["lines"], json!({}));
}

const PICTURED: &str = "\\documentclass{article}\n\\usepackage{tikz}\n\\begin{document}\nFirst paragraph.\n% a comment\n\\begin{tikzpicture}\n\\draw (0,0) -- (1,1);\n\\end{tikzpicture}\n\nLast paragraph.\n\\end{document}\n";

const PICTURED_SYNCTEX: &str = "SyncTeX Version:1\nInput:1:main.tex\nOutput:pdf\nMagnification:1000\nUnit:1\nX Offset:0\nY Offset:0\nContent:\n{1\n[1,4:4736286,46220574:26673152,41484288,0\n(1,4:8799518,8865054:22609920,455111,0\ng1,4:11475574,8865054\n)\n(1,7:8799518,20000000:5000000,4000000,0\ng1,7:9000000,20000000\n)\n]\n}1\n{2\n[1,10:4736286,46220574:26673152,41484288,0\n(1,10:8799518,8865054:22609920,455111,0\ng1,10:11475574,8865054\n)\n]\n}2\nPostamble:\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_delayed_live_document_maps_new_lines_against_the_source_that_produced_it() {
    let (rig, preview, doc) = live(&[("main.tex", PICTURED)], "");
    let pdf = with_synctex(&rig, "live.pdf", PICTURED_SYNCTEX);
    let typeset = preview.revision();
    let inserted = "% inserted before the previous PDF arrives\n";
    doc.edit(0, 0, inserted, None, false);
    doc.select(TextRange::default(), false);
    preview.typeset(&pdf, 2, typeset);
    rig.event("liveDocument", |_| true);
    assert_eq!(forward(&rig, 11)["page"], 2.0);
    let back = back_from(&rig, &forward(&rig, 8));
    assert_eq!(back["line"], 7);
    assert_eq!(back["column"], 0);
}

/// Where a PDF of the live output goes, with SyncTeX that says `synctex` beside it.
fn with_synctex(rig: &Rig, pdf: &str, synctex: &str) -> PathBuf {
    let pdf = rig.library.path(pdf);
    fs::write(pdf.with_extension("synctex"), synctex).unwrap();
    pdf
}

/// Where a line of the main file is on its page.
fn forward(rig: &Rig, line: u32) -> Value {
    rig.call(
        "SynctexForward",
        json!({ "file": "main.tex", "line": line }),
    )
}

/// The place in the source of the middle of a box `forward` answered.
fn back_from(rig: &Rig, place: &Value) -> Value {
    let [h, v, height] = ["h", "v", "height"].map(|key| place[key].as_f64().unwrap());
    let at = json!({ "page": place["page"], "x": h + 1.0, "y": v - height / 2.0 });
    rig.call("SynctexInverse", at)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_follow_for_a_superseded_pdf_is_dropped() {
    let (rig, preview, doc) = live(&[("main.tex", PICTURED)], "");
    let first = with_synctex(&rig, "first.pdf", PICTURED_SYNCTEX);
    let changed = PICTURED_SYNCTEX
        .replace("{2\n", "{3\n")
        .replace("}2\n", "}3\n");
    let next = with_synctex(&rig, "next.pdf", &changed);
    preview.typeset(&first, 2, preview.revision());
    rig.event("liveDocument", |_| true);
    rig.forget();
    let caret = PICTURED.find("Last paragraph.").unwrap();
    let (start, length) = (caret as u32, 0);
    doc.select(TextRange { start, length }, false);
    doc.with(|_| {
        wait_until("the caret settles after the follow starts", || {
            *preview.caret.lock().unwrap() == Some(caret)
        });
        preview.typeset(&next, 3, preview.revision());
        rig.event("liveDocument", |_| true);
    });
    assert_eq!(rig.event("liveFollow", |_| true)["page"], 3.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_live_source_maps_inverse_sync_against_its_saved_text() {
    let (rig, preview, doc) = live(&[("main.tex", PICTURED), ("ch.tex", CHAPTER)], "");
    let pdf = with_synctex(&rig, "live.pdf", PICTURED_SYNCTEX);
    preview.typeset(&pdf, 2, preview.revision());
    rig.event("liveDocument", |_| true);
    let last = forward(&rig, 10);
    doc.edit(0, 0, &"% comment\n".repeat(20), None, false);
    rig.open_document("ch.tex");
    assert!(rig.sessions.document(SESSION, "main.tex").is_none());
    let back = back_from(&rig, &last);
    assert_eq!(back["file"], "main.tex");
    assert_eq!(back["line"], 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn live_preview_follows_the_caret_and_edits_but_not_from_lines_that_typeset_nothing() {
    let (rig, preview, doc) = live(&[("main.tex", PICTURED)], "");
    let pdf = with_synctex(&rig, "live.pdf", PICTURED_SYNCTEX);
    preview.typeset(&pdf, 2, preview.revision());
    rig.event("liveDocument", |_| true);
    let start = |line: usize| {
        let before = PICTURED.split_inclusive('\n').take(line - 1);
        before.map(str::len).sum::<usize>()
    };
    let caret = |line| {
        let start = start(line) as u32;
        doc.select(TextRange { start, length: 0 }, false);
    };
    let followed = |moved: &dyn Fn()| {
        rig.forget();
        moved();
        rig.event("liveFollow", |_| true)["page"].as_f64()
    };
    assert_eq!(followed(&|| caret(10)), Some(2.0));
    let typed = || drop(doc.edit(start(10) as u32, 0, "More ", None, false));
    assert_eq!(followed(&typed), Some(2.0));
    assert_eq!(followed(&|| caret(4)), Some(1.0));
    rig.forget();
    for line in [2, 3, 5, 7] {
        caret(line);
        // The caret settles 150 ms after it moves, after the follow it asked for at 120 ms.
        wait_until("the caret settles", || {
            *preview.caret.lock().unwrap() == Some(start(line))
        });
        rig.listen(Duration::ZERO);
        assert!(!rig.heard("liveFollow"), "line {line}");
    }
    let empty = json!({ "file": "main.tex", "line": 5 });
    let refused = rig.refusal("SynctexForward", empty);
    assert_eq!(refused.id(), "no_output_here");
    let back = back_from(&rig, &forward(&rig, 7));
    assert_eq!(back["line"], 6);
    assert_eq!(back["column"], 0);
    doc.edit(start(4) as u32, 0, "A new line.\n", None, false);
    assert_eq!(forward(&rig, 11)["page"], 2.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_output_claiming_more_than_was_sent_ends_the_preview_which_needs_attention_until_its_log_closes()
 {
    let (rig, preview, _) = live(&[("main.tex", MAIN)], "");
    preview.send(LiveEvent::Synced(preview.revision() + 1));
    rig.event("liveAlert", |_| true);
    let failed =
        |l: &Value| l["phase"] == "stopped" && l["failures"].as_array().unwrap().len() == 1;
    assert_eq!(rig.section("live", failed)["attention"], true);
    assert!(!preview.running());
    rig.call("LiveLog", json!({ "shown": true }));
    rig.call("LiveLog", json!({ "shown": false }));
    rig.section("live", |l| failed(l) && l["attention"] == false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_error_is_placed_by_its_root_relative_name_with_the_main_file_in_a_folder() {
    let files = [
        ("sub/main.tex", MAIN),
        ("ch.tex", BROKEN),
        (".texlocal.json", r#"{"mainFile":"sub/main.tex"}"#),
    ];
    let (rig, preview) = Rig::previewing(&files, |_| {});
    // A later watcher read must not send a new source after this fake's only acknowledgement.
    rig.call("StartLive", json!({}));
    rig.open_document("ch.tex");
    *preview.log.lock().unwrap() =
        "(sub/main.tex (ch.tex\n! Undefined control sequence.\nl.3 \\undefinedcommand\n".into();
    preview.send(LiveEvent::Synced(preview.revision()));
    preview.send(LiveEvent::Done(RunEnd::Complete));
    let live = rig.section("live", |l| !l["lines"]["ch.tex"].is_null());
    assert_eq!(live["lines"]["ch.tex"][0]["line"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_restarts_a_running_live_preview() {
    let (rig, preview) = Rig::previewing(&[("main.tex", MAIN)], |_| {});
    rig.call("StartLive", json!({}));
    rig.section("live", |l| l["phase"] == "running");
    rig.forget();
    rig.call("Clean", json!({}));
    rig.section("live", |l| l["phase"] == "starting");
    rig.section("live", |l| l["phase"] == "running");
    assert!(preview.running());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remembered_live_preview_starts_at_open_and_only_compile_builds_beside_it() {
    let main = "\\documentclass{article}\n\\begin{document}\nHi.\n\\end{document}\n";
    let (rig, preview) = Rig::previewing(&[("main.tex", main)], stub_tex);
    rig.call("StartLive", json!({}));
    rig.call("CloseProject", json!({}));
    assert!(!preview.running());
    rig.forget();
    let again = rig.session(2);
    again.call("OpenProject", json!({ "id": rig.id, "autoCompile": true }));
    rig.section("live", |l| l["phase"] == "running");
    again.call("Open", json!({ "path": "main.tex" }));
    let doc = rig.sessions.document(2, "main.tex").unwrap();
    doc.edit(0, 0, "% more\n", None, false);
    again.call("Save", json!({ "reporting": true }));
    assert_eq!(said_of(&rig, &["build"]), ["build"]);
    again.call("Compile", json!({}));
    rig.section("build", |b| b["compiling"] == true);
}

fn compiling_slowly() -> Rig {
    let main = "\\documentclass{article}\n% slowly\n\\begin{document}\n\\end{document}\n";
    let rig = Rig::open_with(&[("main.tex", main)], stub_tex);
    rig.call("Compile", json!({}));
    rig
}

const SLEEPS: &str = "#!/bin/sh\necho $$ > \"$0.pid\"\nexec sleep 30\n";

fn alive(pid: &Path) -> bool {
    let pid = fs::read_to_string(pid).unwrap();
    let alive = std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status();
    alive.unwrap().success()
}

#[tokio::test(flavor = "multi_thread")]
async fn kill_all_ends_every_child_and_starts_none_after() {
    let rig = compiling_slowly();
    program(&rig.library.path("tex/bin/tlmgr"), SLEEPS);
    program(&rig.library.path("slow/latexmk"), SLEEPS);
    let (build, tlmgr, probe) = (
        rig.root().join("build/child"),
        rig.library.path("tex/bin/tlmgr.pid"),
        rig.library.path("slow/latexmk.pid"),
    );
    let install = rig.send(SESSION, "ApplyFix", json!({ "id": "install:x.sty" }));
    wait_until("the install starts", || tlmgr.exists());
    let checked = rig.send_library("SetTexDir", json!({ "dir": rig.library.path("slow") }));
    wait_until("the probe starts", || build.exists() && probe.exists());
    rig.library.call("KillAll", json!({}));
    wait_until("every child ends", || {
        ![&build, &tlmgr, &probe]
            .map(|pid| alive(pid))
            .contains(&true)
    });
    let built = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(built["result"]["stopped"], true);
    assert!(rig.reply(install).is_err());
    assert_eq!(rig.reply(checked).unwrap()["available"], false);
    fs::remove_file(&probe).unwrap();
    rig.app().call("CheckTex", json!({}));
    assert!(!probe.exists(), "a probe started after KillAll");
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_a_project_ends_the_install_it_started() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], stub_tex);
    program(&rig.library.path("tex/bin/tlmgr"), SLEEPS);
    let tlmgr = rig.library.path("tex/bin/tlmgr.pid");
    let install = rig.send(SESSION, "ApplyFix", json!({ "id": "install:x.sty" }));
    wait_until("the install starts", || tlmgr.exists());
    assert_eq!(rig.call("CloseProject", json!({})), true);
    wait_until("the install ends", || !alive(&tlmgr));
    assert!(rig.reply(install).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_build_discards_what_it_wrote_and_leaves_other_projects_building() {
    let main = "\\documentclass{article}\n% slowly over\n\\begin{document}\n\\end{document}\n";
    let rig = Rig::open_with(&[("main.tex", main)], stub_tex);
    let other = rig.library.create("Other", "blank");
    let other_build = rig.library.project_root(&other).join("build");
    write(&rig.library.project_root(&other), &[("main.tex", main)]);
    rig.open_in(2, &other);
    rig.call("Compile", json!({}));
    rig.session(2).call("Compile", json!({}));
    let build = rig.root().join("build");
    wait_until("both builds start", || {
        build.join("started").exists() && other_build.join("started").exists()
    });
    rig.call("StopCompile", json!({}));
    rig.event_in(SESSION, "buildFinished", |_| true);
    let result = &rig.section_in(SESSION, "build", |b| !b["result"].is_null())["result"];
    assert_eq!(result["stopped"], true);
    for partial in ["main.aux", "main.pdf", "main.fdb_latexmk"] {
        assert!(!build.join(partial).exists(), "{partial} is discarded");
    }
    wait_until("the build's own processes end", || {
        !alive(&build.join("child"))
    });
    assert!(
        alive(&other_build.join("child")),
        "the other project still builds"
    );
    assert!(other_build.join("main.aux").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_folder_that_came_with_links_is_built_in_without_them() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| {
        stub_tex(library);
        let elsewhere = library.path("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        symlink(elsewhere, library.project_root("P").join("build")).unwrap();
    });
    rig.call("Compile", json!({}));
    rig.section("build", |b| b["result"]["ok"] == true);
    let elsewhere = fs::read_dir(rig.library.path("elsewhere")).unwrap();
    assert_eq!(elsewhere.count(), 0);
    assert!(rig.root().join("build/main.pdf").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_build_keeps_the_last_pdf_it_did_not_touch() {
    let rig = Rig::open_with(&FILES, stub_tex);
    rig.call("Compile", json!({}));
    rig.section("build", |b| b["result"]["ok"] == true);
    let main = "\\documentclass{article}\n% slowly\n\\begin{document}\n\\end{document}\n";
    write(&rig.root(), &[("main.tex", main)]);
    rig.forget();
    rig.call("Compile", json!({}));
    let build = rig.root().join("build");
    wait_until("the build starts", || build.join("started").exists());
    rig.call("StopCompile", json!({}));
    rig.section("build", |b| b["result"]["stopped"] == true);
    assert!(!build.join("main.aux").exists());
    assert_eq!(
        fs::read_to_string(build.join("main.pdf")).unwrap(),
        "%PDF-1.4\n"
    );
    write(
        &rig.root(),
        &[("main.tex", &main.replace("slowly", "slowly over"))],
    );
    fs::remove_file(build.join("started")).unwrap();
    rig.forget();
    rig.call("Compile", json!({}));
    wait_until("the build starts over", || build.join("started").exists());
    rig.call("StopCompile", json!({}));
    rig.section("build", |b| b["compiling"] == false);
    assert!(!build.join("main.pdf").exists());
    assert_eq!(rig.section("shownPdf", |_| true)["path"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_answers_once_the_build_it_stopped_has_ended() {
    let rig = compiling_slowly();
    rig.forget();
    assert_eq!(rig.call("CloseProject", json!({})), true);
    let said = said_of(&rig, &["lifecycle", "buildFinished", "library", "reply"]);
    assert_eq!(said[..2], ["lifecycle", "buildFinished"]);
    assert_eq!(said[2..], ["lifecycle", "library", "reply"]);
    rig.section("lifecycle", |l| l["type"] == "closing");
    rig.section("lifecycle", |l| l["type"] == "closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_auto_compile_on_builds_after_a_save() {
    let rig = Rig::open_with(&FILES, stub_tex);
    rig.call("SetOptions", json!({ "autoCompile": true }));
    rig.open_document("ch.tex")
        .edit(0, 0, "% more\n", None, false);
    rig.call("Save", json!({ "reporting": true }));
    let started = rig.section("build", |b| b["compiling"] == true);
    assert_eq!(started["auto"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn tex_is_looked_for_at_start_so_an_auto_build_waits_on_no_client() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], stub_tex);
    assert_eq!(rig.tex["available"], true);
    rig.call("CloseProject", json!({}));
    let auto = json!({ "id": rig.id, "autoCompile": true });
    rig.session(2).call("OpenProject", auto);
    let started = rig.section_in(2, "build", |b| b["compiling"] == true);
    assert_eq!(started["auto"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn tex_commands_run_in_the_order_sent_so_the_last_one_says_if_tex_is_found() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], stub_tex);
    let found = rig.library.path("found");
    program(&found.join("latexmk"), LATEXMK);
    let slow = "#!/bin/sh\nsleep 1\nexit 1\n";
    program(&rig.library.path("tex/bin/latexmk"), slow);
    let checked = rig.send_library("CheckTex", json!({}));
    let set = rig.send_library("SetTexDir", json!({ "dir": found }));
    let id = |e: &Value| e["value"]["id"].clone();
    let first = rig.find(|e| e["type"] == "reply" && (id(e) == checked || id(e) == set));
    assert_eq!(id(&first), checked);
    assert_eq!(rig.reply(checked).unwrap()["available"], false);
    assert_eq!(rig.reply(set).unwrap()["available"], true);
    rig.call("SetOptions", json!({ "autoCompile": true }));
    rig.set(json!({}));
    rig.section("build", |b| b["compiling"] == true);
}

#[tokio::test(flavor = "multi_thread")]
async fn tex_status_is_sent_again_only_when_it_changes_and_before_the_reply_that_changed_it() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], stub_tex);
    let failing = rig.library.path("failing");
    program(&failing.join("latexmk"), "#!/bin/sh\nexit 1\n");
    rig.forget();
    rig.app().call("SetTexDir", json!({ "dir": failing }));
    let library = ["library", "reply"];
    assert_eq!(said_of(&rig, &library), library);
    let tex = rig.find(|e| e["type"] == "library")["value"]["value"].take();
    assert_eq!(tex["available"], false);
    assert_eq!(tex["texDir"], json!(failing));
    rig.forget();
    rig.app().call("CheckTex", json!({}));
    assert_eq!(said_of(&rig, &library), ["reply"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tex_folders_chosen_together_both_land_and_keep_what_the_file_already_had() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| {
        stub_tex(library);
        program(&library.path("texpresso/texpresso"), "#!/bin/sh\n");
        library.set_app_settings(&json!({ "later": true }));
    });
    let (texpresso, tex) = (rig.library.path("texpresso"), rig.library.path("tex/bin"));
    let sent = [
        rig.send_library("SetTexpressoDir", json!({ "dir": texpresso })),
        rig.send_library("SetTexDir", json!({ "dir": tex })),
    ];
    for id in sent {
        rig.reply(id).unwrap();
    }
    let stored = read_json(&rig.library.path("state/.texlocal-app.json"));
    let expected = json!({ "later": true, "texDir": tex, "texpressoDir": texpresso });
    assert_eq!(stored, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_exit_drains_stderr_before_publishing_ended() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| {
        let script = r#"#!/usr/bin/python3
import os, sys, time
print('["live",4]', flush=True)
print('["page",0,"JVBER"]', flush=True)
while not os.path.exists("finish"): time.sleep(0.01)
parent = os.getpid()
read, write = os.pipe()
if os.fork() == 0:
    os.setsid()
    os.write(write, b"x")
    while os.getppid() == parent: time.sleep(0.01)
    time.sleep(0.1)
    print("fatal-final", file=sys.stderr, flush=True)
    os._exit(0)
os.read(read, 1)
os._exit(1)
"#;
        let texpresso = library.path("texpresso");
        program(&texpresso.join("texpresso"), script);
        library.set_app_settings(&json!({ "texpressoDir": texpresso }));
    });
    rig.call("StartLive", json!({}));
    rig.event("livePage", |_| true);
    rig.call("LiveLog", json!({ "shown": true }));
    rig.listen(Duration::from_millis(250));
    rig.forget();
    fs::write(rig.root().join("finish"), "").unwrap();
    rig.section("live", |l| l["phase"] == "stopped");
    rig.listen(Duration::from_millis(250));
    assert!(rig.heard("liveLog"));
    let log = rig.section("liveLog", |_| true);
    assert!(log.as_str().unwrap().contains("fatal-final"));
}

#[tokio::test(flavor = "multi_thread")]
async fn live_preview_runs_texpresso_on_the_tex_path_so_it_reaches_kpsewhich_in_another_folder() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| {
        stub_tex(library);
        let kpsewhich = "#!/bin/sh\necho '[\"page\",0,\"JVBER\"]'\n";
        program(&library.path("tex/bin/kpsewhich"), kpsewhich);
        // As TeXpresso does, this asks kpsewhich on its PATH for the TeX Live tree before typesetting.
        let texpresso = r#"#!/bin/sh
echo '["live",4]'
kpsewhich --all -engine=xetex ls-R || exit
while read -r _; do :; done
"#;
        program(&library.path("texpresso/texpresso"), texpresso);
        let (tex, texpresso) = (library.path("tex/bin"), library.path("texpresso"));
        library.set_app_settings(&json!({ "texDir": tex, "texpressoDir": texpresso }));
    });
    rig.forget();
    rig.call("StartLive", json!({}));
    let typeset_or_stopped = |e: &Value| {
        let event = &e["value"]["event"];
        let section = &event["value"];
        event["type"] == "livePage"
            || section["type"] == "live" && section["value"]["phase"] == "stopped"
    };
    let first = rig.find(typeset_or_stopped)["value"]["event"].take();
    assert_eq!(first["type"], "livePage", "{first}");
}

#[tokio::test(flavor = "multi_thread")]
async fn autosave_waits_while_text_is_composed() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    let disk = || rig.read("ch.tex");
    doc.compose(true);
    doc.edit(0, 0, "ü", None, false);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(disk(), CHAPTER);
    doc.compose(false);
    wait_until("the composed text was never saved", || disk() != CHAPTER);
    assert_eq!(disk(), format!("ü{CHAPTER}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_projects_latexmkrc_is_read_only_with_shell_escape_granted() {
    let rig = Rig::open_with(&FILES, stub_tex);
    let args = || rig.read("build/args");
    rig.build();
    assert!(args().lines().any(|a| a == "-norc"));
    assert!(args().lines().any(|a| a == "-synctex=-1"));
    assert!(!args().contains("-shell-escape"));
    rig.forget();
    rig.set(json!({ "shellEscape": true }));
    rig.build();
    assert!(args().lines().any(|a| a == "-shell-escape"));
    assert!(!args().lines().any(|a| a == "-norc"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fix_adds_the_package_a_command_needs() {
    let main = "\\documentclass{article}\n\\begin{document}\n\\toprule\n\\end{document}\n";
    let rig = Rig::open(&[("main.tex", main)]);
    rig.open_document("main.tex");
    let fixed = rig.call("ApplyFix", json!({ "id": "package:booktabs" }));
    let edit = &fixed["edits"]["edits"][0];
    assert_eq!(edit["text"], "\n\\usepackage{booktabs}");
    assert_eq!(edit["start"], "\\documentclass{article}".len());
    rig.refuses(
        "ApplyFix",
        json!({ "id": "format:disk" }),
        ErrorKind::Invalid,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn naming_a_version_with_nothing_changed_keeps_the_last_ones_name() {
    let rig = project();
    rig.call("SaveVersion", json!({ "name": "Submitted" }));
    rig.call("SaveVersion", json!({ "name": "Camera-ready" }));
    let versions = rig.call("ListVersions", json!({}));
    assert_eq!(names(&versions, "name"), ["Camera-ready", "Submitted"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_opened_in_place_keeps_its_own_build_folder_as_sources() {
    let rig = project();
    let entry = json!({ "folder": "build", "name": "plot.tex", "dir": false });
    rig.refuses("CreateEntry", entry.clone(), ErrorKind::Invalid);
    let folder = rig.library.path("Thesis");
    write(&folder, &[("main.tex", MAIN), ("build/fig.png", "png")]);
    let opened = rig.app().ask("OpenPath", json!({ "path": folder }));
    let id = opened.unwrap()["project"]["id"].clone();
    rig.open_in(2, &id);
    let tree = rig.section_in(2, "tree", |_| true);
    assert_eq!(names(&tree, "name"), ["build", "main.tex"]);
    rig.session(2)
        .call("SaveVersion", json!({ "name": "Draft" }));
    let versions = rig.session(2).call("ListVersions", json!({}));
    let first = &versions.as_array().unwrap().last().unwrap()["changed"];
    assert_eq!(names(first, "path"), ["build/fig.png", "main.tex"]);
    assert_eq!(rig.session(2).call("CreateEntry", entry), "build/plot.tex");
    fs::write(folder.join("build/new.png"), "png").unwrap();
    rig.section_in(2, "tree", |t| t.to_string().contains("new.png"));
    let dest = rig.library.path("Thesis.zip");
    rig.session(2)
        .call("ExportZip", json!({ "dest": dest, "forArxiv": false }));
    let exported = [
        "build/",
        "build/fig.png",
        "build/new.png",
        "build/plot.tex",
        "main.tex",
    ];
    assert_eq!(zip_names(&dest), exported);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_file_restored_unchanged_releases_its_question_and_saves_the_edits() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    let path = rig.root().join("ch.tex");
    doc.edit(0, 0, "mine ", None, false).unwrap();
    fs::remove_file(&path).unwrap();
    asked(&rig, "ch.tex", "gone");
    rig.section("tree", |tree| {
        !names(tree, "path").contains(&"ch.tex".into())
    });
    rig.forget();

    fs::write(&path, CHAPTER).unwrap();
    rig.section("tree", |tree| {
        names(tree, "path").contains(&"ch.tex".into())
    });
    assert_eq!(rig.call("Save", json!({ "reporting": true })), true);
    rig.section("documents", |documents| {
        documents.as_array().unwrap().iter().any(|doc| {
            doc["path"] == "ch.tex" && doc["conflict"].is_null() && doc["asking"] == false
        })
    });
    assert_eq!(fs::read_to_string(path).unwrap(), format!("mine {CHAPTER}"));
    assert_eq!(rig.call("CloseProject", json!({})), true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_live_acknowledgement_keeps_the_shown_pdfs_source_snapshot() {
    let (rig, preview) = Rig::previewing(&[("main.tex", PICTURED)], |_| {});
    let pdf = rig.library.path("live.pdf");
    fs::write(pdf.with_extension("synctex"), PICTURED_SYNCTEX).unwrap();
    let doc = rig.open_document("main.tex");
    rig.call("StartLive", json!({}));
    let typeset = preview.revision();
    preview.typeset(&pdf, 2, typeset);
    rig.event("liveDocument", |_| true);
    doc.edit(0, 0, &"% comment\n".repeat(20), None, false);
    wait_until("the edit reaches Live Preview", || {
        preview.revision() > typeset
    });
    preview.send(LiveEvent::Synced(preview.revision()));
    let moved = json!({ "file": "main.tex", "line": 30 });
    assert_eq!(rig.call("SynctexForward", moved)["page"], 2.0);
}

#[tokio::test(flavor = "multi_thread")]
async fn importing_a_folder_leaves_nested_links_unread() {
    let rig = project();
    let folder = rig.library.path("Import");
    let outside = rig.library.path("External");
    write(&folder, &[("plot.png", "png")]);
    write(&outside, &[("private.png", "private")]);
    symlink(&outside, folder.join("linked")).unwrap();
    chmod(&outside, 0o0);
    let asked = rig.send(
        SESSION,
        "ImportFiles",
        json!({ "dir": "", "paths": [folder] }),
    );
    let imported = rig.reply(asked);
    chmod(&outside, 0o755);
    assert_eq!(imported.unwrap()["existing"], json!([]));
    assert_eq!(
        fs::read(rig.root().join("Import/plot.png")).unwrap(),
        b"png"
    );
    assert!(!rig.root().join("Import/linked").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn linked_sources_reload_after_external_edits_and_retargeting_the_folder() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| {
        for (folder, text) in [("one", "first\n"), ("two", "second\n")] {
            write(&library.path(folder), &[("ch.tex", text)]);
        }
        symlink(
            library.path("one"),
            library.project_root("P").join("shared"),
        )
        .unwrap();
    });
    let doc = rig.open_document("shared/ch.tex");
    let written = rig.library.path("one/written");
    fs::write(&written, "first edited\n").unwrap();
    fs::rename(&written, rig.library.path("one/ch.tex")).unwrap();
    take_reload(&rig, &doc);
    assert_eq!(doc.with(|source| source.text()), "first edited\n");
    rig.call("Save", json!({ "reporting": false }));

    let next = rig.root().join(".next-link");
    symlink(rig.library.path("two"), &next).unwrap();
    fs::rename(next, rig.root().join("shared")).unwrap();
    take_reload(&rig, &doc);
    assert_eq!(doc.with(|source| source.text()), "second\n");
    rig.call("Save", json!({ "reporting": false }));

    let written = rig.library.path("two/written");
    fs::write(&written, "second edited\n").unwrap();
    fs::rename(&written, rig.library.path("two/ch.tex")).unwrap();
    take_reload(&rig, &doc);
    assert_eq!(doc.with(|source| source.text()), "second edited\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn bibliography_actions_follow_the_just_edited_document_without_waiting_for_the_outline() {
    let rig = Rig::open(&[
        ("main.tex", "\\bibliography{old}\n"),
        ("old.bib", ""),
        ("new.bib", "@book{cited, title={The TeXbook}}\n"),
    ]);
    let doc = rig.open_document("main.tex");
    rig.section("outline", |o| !o.is_null());
    doc.edit(0, 19, "\\cite{cited}\n\\bibliography{new}\n", None, false)
        .unwrap();
    let findings = rig.call("TidyBibliography", json!({}));
    assert_eq!(names(&findings, "kind"), ["missingFields"]);
    let entry = "@article{a, author={Ada Lovelace}, title={Notes}, year={1843}}";
    let added = rig.call("AddCitation", json!({ "entry": entry }));
    assert_eq!(added["file"], "new.bib");
    assert!(rig.read("new.bib").contains("Lovelace"));
    assert!(rig.read("old.bib").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetched_citation_is_added_to_the_named_bibliography_once() {
    let rig = Rig::open(&[
        ("main.tex", "\\cite{x}\n\\bibliography{refs}\n"),
        ("refs.bib", "@book{knuth1984, title = {The TeXbook}}"),
        ("other.bib", ""),
    ]);
    rig.open_document("main.tex");
    rig.section("outline", |o| !o.is_null());
    let fetched = "@article{Abbott_2016, title={Observation of Gravitational Waves}, \
                   DOI={10.1103/PhysRevLett.116.061102}, author={Abbott, B. P.}, year={2016}}";
    let added = rig.call("AddCitation", json!({ "entry": fetched }));
    assert_eq!(added["key"], "abbott2016observation");
    assert_eq!(added["file"], "refs.bib");
    assert!(!added["edits"].is_null());
    let bib = rig.read("refs.bib");
    assert!(
        bib.starts_with(
            "@book{knuth1984, title = {The TeXbook}}\n\n@article{abbott2016observation,\n  author"
        ),
        "{bib}"
    );
    let again = rig.call(
        "AddCitation",
        json!({ "entry": fetched.replace("PhysRevLett", "physrevlett") }),
    );
    assert_eq!(again["key"].as_str(), Some("abbott2016observation"));
    assert_eq!(again["edits"].is_null(), true);
    assert_eq!(rig.read("refs.bib"), bib);
    let plain =
        json!({ "entry": "@misc{item, author={Ada Lovelace}, title={Notes}, year={1843}}" });
    let twice = [(); 2].map(|()| rig.call("AddCitation", plain.clone()));
    assert_eq!(
        twice.each_ref().map(|added| added["edits"].is_null()),
        [false, true]
    );
    assert_eq!(
        twice.map(|added| added["key"].clone()),
        ["lovelace1843notes"; 2]
    );
    rig.refuses(
        "AddCitation",
        json!({ "entry": "<html>" }),
        ErrorKind::Invalid,
    );
}

const ZOTERO_ITEMS: &str = r#"[
    {"key": "X42A7DEE", "meta": {"parsedDate": "2016-02-11"}, "data": {"key": "X42A7DEE",
     "itemType": "journalArticle", "title": "Observation of Gravitational Waves", "date": "2016-02-11",
     "creators": [{"creatorType": "author", "firstName": "B. P.", "lastName": "Abbott"}],
     "publicationTitle": "Physical Review Letters"}},
    {"key": "BCDF2345", "meta": {"parsedDate": "1984"}, "data": {"key": "BCDF2345", "itemType": "book",
     "title": "The TeXbook", "date": "1984", "creators": [], "publisher": "Addison-Wesley"}}
]"#;

/// Zotero 7 with Better BibTeX, as their documentation and source describe them.
fn zotero_with_better_bibtex(request: &str) -> (u16, String) {
    assert!(
        request.contains("\r\nZotero-API-Version: 3\r\n"),
        "{request}"
    );
    let rpc = |result: Value| json!({ "jsonrpc": "2.0", "result": result, "id": 1 }).to_string();
    let entry =
        "@article{LIGO2016,\n  title = {Observation of Gravitational Waves},\n  year = {2016}\n}\n";
    match request.lines().next().unwrap() {
        line if line.starts_with("GET /api/users/0/items?q=gravitational%20waves&") => {
            (200, ZOTERO_ITEMS.into())
        }
        "POST /better-bibtex/json-rpc HTTP/1.1" if request.contains(r#""item.citationkey""#) => {
            (200, rpc(json!({ "X42A7DEE": "LIGO2016" })))
        }
        "POST /better-bibtex/json-rpc HTTP/1.1"
            if request.contains(r#"[["LIGO2016"],"bibtex"]"#) =>
        {
            (200, rpc(json!(entry)))
        }
        _ => (404, "No endpoint found\n".into()),
    }
}

/// Zotero 7 without Better BibTeX.
fn zotero_alone(request: &str) -> (u16, String) {
    match request.lines().next().unwrap() {
        "GET /api/users/0/items/BCDF2345?format=bibtex HTTP/1.1" => (
            200,
            "\n@book{knuth_texbook_1984,\n\ttitle = {The {TeXbook}},\n\tauthor = {Knuth, Donald E.},\n\tyear = {1984}\n}\n"
                .into(),
        ),
        _ => (404, "No endpoint found\n".into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn zoteros_items_are_found_marked_and_added_under_better_bibtexs_keys_or_else_our_own() {
    let port = common::serve(zotero_with_better_bibtex).port;
    let bib = "@book{knuth, title = {The {TeXbook}}, year = {1984}}\n";
    let rig = Rig::open_with(
        &[("main.tex", "\\bibliography{refs}\n"), ("refs.bib", bib)],
        |library| {
            library.service.ask_zotero_at(port);
        },
    );
    let found = rig.call("FindInZotero", json!({ "query": " gravitational waves " }));
    assert_eq!(
        found[0],
        json!({
            "id": "zotero:X42A7DEE",
            "title": "Observation of Gravitational Waves",
            "authors": ["B. P. Abbott"],
            "year": 2016,
            "venue": "Physical Review Letters",
            "source": "zotero",
            "inBibliography": null
        })
    );
    assert_eq!(found[1]["inBibliography"], "knuth");
    let added = rig.call("AddReference", json!({ "id": "zotero:X42A7DEE" }));
    assert_eq!(added["key"], "LIGO2016");
    assert_eq!(added["file"], "refs.bib");
    assert_eq!(
        rig.read("refs.bib"),
        format!(
            "{bib}\n@article{{LIGO2016,\n  title = {{Observation of Gravitational Waves}},\n  year = {{2016}}\n}}\n"
        )
    );
    let with_both = rig.read("refs.bib");
    rig.library
        .service
        .ask_zotero_at(common::serve(zotero_alone).port);
    let had = rig.call("AddReference", json!({ "id": "zotero:BCDF2345" }));
    assert_eq!(had["key"], "knuth");
    assert_eq!(rig.read("refs.bib"), with_both);
    let missing = rig.ask("AddReference", json!({ "id": "zotero:ZZZZZZZZ" }));
    assert_eq!(missing.unwrap_err().kind, ErrorKind::NotFound);

    let port = common::serve(zotero_alone).port;
    let files = [("main.tex", "\\bibliography{refs}\n"), ("refs.bib", "")];
    let rig = Rig::open_with(&files, |library| {
        library.service.ask_zotero_at(port);
    });
    let added = rig.call("AddReference", json!({ "id": "zotero:BCDF2345" }));
    assert_eq!(added["key"], "knuth1984texbook");
}

#[tokio::test(flavor = "multi_thread")]
async fn zotero_closed_not_allowing_other_applications_or_too_old_says_so() {
    let rig = Rig::open(&[("main.tex", "Text.\n")]);
    let closed = common::closed_port();
    let not_allowed = common::serve(|_| (403, "Local API is not enabled".into())).port;
    let old = common::serve(|_| (404, "No endpoint found\n".into())).port;
    for (port, said) in [
        (closed, "zotero_not_running"),
        (not_allowed, "zotero_not_allowed"),
        (old, "zotero_too_old"),
    ] {
        rig.library.service.ask_zotero_at(port);
        let asked = rig.send(SESSION, "FindInZotero", json!({ "query": "waves" }));
        let refused = rig.reply(asked).unwrap_err();
        assert_eq!(refused.message["id"], said);
    }
    // Something that takes the connection and says nothing: the failure is in curl's words alone.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    rig.library
        .service
        .ask_zotero_at(silent.local_addr().unwrap().port());
    std::thread::spawn(move || silent.incoming().for_each(drop));
    let asked = rig.send(SESSION, "FindInZotero", json!({ "query": "waves" }));
    let refused = rig.reply(asked).unwrap_err();
    assert_eq!(refused.message["id"], "reference_failed");
    let said = refused.message["text"].as_str().unwrap();
    assert!(said.contains(":\ncurl: ("), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reference_is_refused_without_a_doi_or_arxiv_identifier() {
    let rig = Rig::open(&[("main.tex", "Text.\n")]);
    for id in ["", "hello", "see 1706.03762 here"] {
        let id = json!({ "id": id });
        let refused = rig.refusal("AddReference", id);
        assert_eq!(refused.kind, ErrorKind::Invalid);
    }
    assert!(!rig.root().join("references.bib").exists());
}

/// Reaches arxiv.org, so it is run by hand: `cargo test -p texlocal-core -- --ignored a_reference_is_fetched`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the internet"]
async fn a_reference_is_fetched_by_its_arxiv_identifier_and_added() {
    let rig = Rig::open(&[("main.tex", "Text.\n")]);
    rig.open_document("main.tex");
    let added = rig.call("AddReference", json!({ "id": "arXiv:1706.03762v5" }));
    assert_eq!(added["file"], "references.bib");
    assert!(rig.read("references.bib").contains("1706.03762"));
    let missing = json!({ "id": "10.9999/no-such-record" });
    let refused = rig.refusal("AddReference", missing);
    assert_eq!(refused.kind, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetched_citation_avoids_keys_typed_since_the_last_scan() {
    let rig = Rig::open(&[
        ("main.tex", "\\cite{x}\n\\bibliography{refs}\n"),
        ("refs.bib", ""),
    ]);
    rig.section("outline", |o| !o.is_null());
    let doc = rig.open_document("refs.bib");
    doc.edit(
        0,
        0,
        "@book{lovelace1843notes,title={Existing}}",
        None,
        false,
    )
    .unwrap();
    let added = rig.call(
        "AddCitation",
        json!({ "entry": "@misc{k,author={Ada Lovelace},title={Notes},year={1843}}" }),
    );
    assert_eq!(added["key"], "lovelace1843notesa");
    let edit = &added["edits"]["edits"]["edits"][0];
    doc.edit(
        edit["start"].as_u64().unwrap() as u32,
        0,
        edit["text"].as_str().unwrap(),
        None,
        false,
    )
    .unwrap();
    let bib = doc.with(|source| source.text());
    assert_eq!(bib.matches("{lovelace1843notes,").count(), 1);
    assert_eq!(bib.matches("{lovelace1843notesa,").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_tidying_proposed_edits_the_open_document_and_keeps_a_version_before() {
    let refs = "@book{a, author={Ada Lovelace}, title={Notes}, year={1843}}\n\
                @book{b, author={A. Lovelace}, title={Notes}, year={1843}}\n";
    let rig = Rig::open(&[
        (
            "main.tex",
            "\\cite{b} and \\cite{a}\n\\bibliography{refs}\n",
        ),
        ("refs.bib", refs),
    ]);
    rig.open_document("main.tex");
    rig.section("outline", |o| !o.is_null());
    let found = rig.call("TidyBibliography", json!({}));
    assert_eq!(
        names(&found, "kind"),
        ["missingFields", "duplicate", "missingFields"]
    );
    let merge = json!({ "type": "merge", "value": { "remove": "b", "keep": "a" } });
    assert_eq!(found[1]["fix"], merge);
    let merged = rig.call("ApplyTidyFix", json!({ "fix": merge }));
    assert_eq!(merged["edits"]["edits"].as_array().unwrap().len(), 1);
    // The open document's citation is the editor's to change, as an edit it can undo.
    assert_eq!(names(&merged["written"], "file"), ["refs.bib"]);
    assert_eq!(
        rig.read("refs.bib"),
        refs.lines().next().unwrap().to_owned() + "\n"
    );
    let edit = &merged["edits"]["edits"][0];
    assert_eq!((&edit["start"], &edit["text"]), (&json!(6), &json!("a")));
    let versions = rig.call("ListVersions", json!({}));
    assert_eq!(versions[0]["reason"], "tidyBibliography");
}

#[tokio::test(flavor = "multi_thread")]
async fn importing_a_library_adds_its_new_references_with_a_version_before() {
    let rig = Rig::open(&[("main.tex", "Text.\n")]);
    rig.open_document("main.tex");
    let folder = tempfile::tempdir().unwrap();
    let library = folder.path().join("My Library.bib");
    fs::write(
        &library,
        "@misc{k, author={Ada Lovelace}, title={Notes}, year={1843}}\n",
    )
    .unwrap();
    let imported = rig.call("ImportReferences", json!({ "path": library }));
    assert_eq!(imported["file"].as_str(), Some("references.bib"));
    assert_eq!(imported["added"], json!(["k"]));
    assert_eq!(
        rig.read("references.bib"),
        "@misc{k, author={Ada Lovelace}, title={Notes}, year={1843}}\n"
    );
    let versions = rig.call("ListVersions", json!({}));
    assert_eq!(versions[0]["reason"], "importReferences");
}

const NOTED: &str =
    "% NOTE(Ada, 2026-12-10): Cite this.\n% REPLY(Ben, 2026-12-11): Done?\nA claim.\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_comment_turned_into_a_todo_note_adds_todonotes_to_the_main_file_with_a_version_before() {
    let main = "\\documentclass{article}\n\\usepackage{amsmath}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
    let rig = Rig::open(&[("main.tex", main), ("ch.tex", NOTED)]);
    rig.open_document("ch.tex");
    let turned = rig.call("CommentAsTodo", json!({ "path": "ch.tex", "line": 2 }));
    assert_eq!(turned["addedTo"], "main.tex");
    assert_eq!(turned["needsPackage"], false);
    assert_eq!(names(&turned["written"], "file"), ["main.tex"]);
    assert_eq!(
        rig.read("main.tex"),
        main.replace("{amsmath}\n", "{amsmath}\n\\usepackage{todonotes}\n")
    );
    // The thread is in the shown document, so it is the editor's to change, as an edit it can undo.
    let notes = "\\todo[author={Ada}]{Cite this.}%\n\\todo[author={Ben}]{Done?}%";
    let end = NOTED.find("\nA claim").unwrap();
    assert_eq!(turned["edits"]["path"], "ch.tex");
    assert_eq!(
        turned["edits"]["edits"],
        json!([{ "start": 0, "length": end, "text": notes }])
    );
    let versions = rig.call("ListVersions", json!({}));
    assert_eq!(versions[0]["reason"], "commentAsTodo");
    assert_eq!(turned["snapshot"], versions[0]["id"]);

    rig.refuses(
        "CommentAsTodo",
        json!({ "path": "ch.tex", "line": 3 }),
        ErrorKind::NotFound,
    );
    rig.refuses(
        "CommentAsTodo",
        json!({ "path": "refs.bib", "line": 1 }),
        ErrorKind::Invalid,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_todo_note_in_the_shown_main_file_is_one_edit_of_it_and_a_document_that_loads_todonotes_gets_nothing_added()
 {
    let main =
        format!("\\documentclass{{article}}\n\\begin{{document}}\n{NOTED}\\end{{document}}\n");
    let rig = Rig::open(&[("main.tex", main.as_str())]);
    rig.open_document("main.tex");
    let before = rig.call("ListVersions", json!({}));
    let turned = rig.call("CommentAsTodo", json!({ "path": "main.tex", "line": 3 }));
    assert_eq!(turned["addedTo"], "main.tex");
    assert_eq!(turned["written"], json!([]));
    let edits = turned["edits"]["edits"].as_array().unwrap();
    assert_eq!(edits[0]["start"], "\\documentclass{article}".len());
    assert_eq!(edits[0]["text"], "\n\\usepackage{todonotes}");
    assert_eq!(edits[1]["start"], main.find("% NOTE").unwrap());
    assert!(turned["snapshot"].is_null(), "{turned}");
    assert_eq!(rig.call("ListVersions", json!({})), before);
    assert_eq!(rig.read("main.tex"), main);

    let loads = "\\documentclass{article}\n\\input{preamble}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
    let rig = Rig::open(&[
        ("main.tex", loads),
        ("preamble.tex", "\\usepackage[obeyFinal]{todonotes}\n"),
        ("ch.tex", NOTED),
    ]);
    rig.open_document("ch.tex");
    let turned = rig.call("CommentAsTodo", json!({ "path": "ch.tex", "line": 1 }));
    assert_eq!(turned["addedTo"], Value::Null);
    assert_eq!(turned["needsPackage"], false);
    assert_eq!(turned["written"], json!([]));
    assert_eq!(rig.read("main.tex"), loads);

    let rig = Rig::open(&[("main.tex", "\\input{ch}\n"), ("ch.tex", NOTED)]);
    rig.open_document("ch.tex");
    let turned = rig.call("CommentAsTodo", json!({ "path": "ch.tex", "line": 1 }));
    assert_eq!(turned["addedTo"], Value::Null);
    assert_eq!(turned["needsPackage"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn limits_are_set_in_settings_and_shown_beside_the_counts_with_what_is_over() {
    let rig = Rig::open_with(&FILES, stub_tex);
    let outline = rig.section("outline", |o| !o.is_null());
    assert_eq!(outline["words"], 7);
    assert_eq!(outline["wordLimit"], Value::Null);
    rig.forget();
    let limits = json!({ "patch": { "wordLimit": 5, "pageLimit": 1 } });
    rig.call("SetSettings", limits);
    let settings = rig.section("project", |_| true)["settings"].take();
    assert_eq!(settings["wordLimit"], 5);
    assert_eq!(settings["pageLimit"], 1);
    let stored = read_json(&rig.root().join(".texlocal.json"));
    assert_eq!(stored["wordLimit"], 5);
    assert_eq!(stored["pageLimit"], 1);
    let outline = rig.section("outline", |o| !o["wordLimit"].is_null());
    assert_eq!(outline["wordLimit"], json!({ "limit": 5, "over": 2 }));
    // A limit changes nothing a build reads, so setting one starts no build.
    rig.listen(Duration::from_millis(300));
    assert!(!rig.heard("build"), "{:?}", rig.said());

    rig.call("Compile", json!({}));
    let build = rig.section("build", |b| !b["result"].is_null());
    assert_eq!(build["pages"], 1);
    assert_eq!(build["pageLimit"], json!({ "limit": 1, "over": 0 }));
    let summary = rig.call("ProjectSummary", json!({}));
    assert_eq!(summary["words"], 7);
    assert_eq!(summary["wordLimit"], json!({ "limit": 5, "over": 2 }));
    assert_eq!(summary["build"]["pages"], 1);
    assert_eq!(
        summary["build"]["pageLimit"],
        json!({ "limit": 1, "over": 0 })
    );
    let headings = rig.call("Headings", json!({}));
    assert_eq!(headings["wordLimit"], json!({ "limit": 5, "over": 2 }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_set_to_nothing_is_cleared_and_the_other_is_left_as_it_is() {
    let limited = |library: &Library| {
        let settings = library.project_root("P").join(".texlocal.json");
        fs::write(settings, r#"{"wordLimit":5,"pageLimit":10}"#).unwrap();
    };
    let rig = Rig::open_with(&FILES, limited);
    let outline = rig.section("outline", |o| !o.is_null());
    assert_eq!(outline["wordLimit"], json!({ "limit": 5, "over": 2 }));
    rig.set(json!({ "wordLimit": 0 }));
    let settings =
        rig.section("project", |p| p["settings"]["wordLimit"].is_null())["settings"].take();
    assert_eq!(settings["pageLimit"], 10);
    let stored = read_json(&rig.root().join(".texlocal.json"));
    assert_eq!(stored.get("wordLimit"), None);
    assert_eq!(stored["pageLimit"], 10);
    rig.section("outline", |o| !o.is_null() && o["wordLimit"].is_null());
    // A patch that leaves a limit out leaves it set.
    rig.set(json!({ "engine": "lualatex" }));
    assert_eq!(
        read_json(&rig.root().join(".texlocal.json"))["pageLimit"],
        10
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reopened_project_shows_the_pages_of_the_pdf_an_earlier_build_left() {
    let built = |library: &Library| {
        let log = "LaTeX2e <2023-11-01> patch level 1\nOutput written on main.pdf (12 pages, 3456 bytes).\n";
        let files = [
            ("build/main.pdf", "%PDF-1.4\n"),
            ("build/main.log", log),
            (".texlocal.json", r#"{"pageLimit":10}"#),
        ];
        write(&library.project_root("P"), &files);
    };
    let rig = Rig::open_with(&FILES, built);
    let build = rig.section("build", |_| true);
    assert_eq!(build["result"], Value::Null);
    assert_eq!(build["pages"], 12);
    assert_eq!(build["pageLimit"], json!({ "limit": 10, "over": 2 }));
    // The log names the LaTeX that made it, which is from before the key that turns tagging on.
    let report = rig.call("TaggingReport", json!({}));
    assert_eq!(names(&report["problems"], "id"), ["latex_too_old_to_tag"]);
    assert_eq!(report["problems"][0]["args"]["release"], "2023-11-01");
    rig.call("Clean", json!({}));
    let cleaned = rig.section("build", |b| b["pages"].is_null());
    assert_eq!(cleaned["pageLimit"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_tagging_on_is_an_edit_to_the_main_file_with_a_version_before_and_off_takes_it_out()
{
    let rig = project();
    let doc = rig.open_document("main.tex");
    assert_eq!(rig.call("TaggingReport", json!({}))["tagging"], "off");
    let on = rig.call("SetTagging", json!({ "on": true }));
    assert_eq!(on["edits"]["path"], "main.tex");
    let line = "\\DocumentMetadata{tagging=on}\n";
    assert_eq!(
        on["edits"]["edits"],
        json!([{ "start": 0, "length": 0, "text": line }])
    );
    // The shown document's edit is the editor's to make, as one a person can undo.
    assert_eq!(on["written"], json!([]));
    assert_eq!(rig.read("main.tex"), MAIN);
    let versions = rig.call("ListVersions", json!({}));
    assert_eq!(versions[0]["reason"], "tagging");
    assert_eq!(on["snapshot"], versions[0]["id"]);
    doc.edit(0, 0, line, None, false);
    assert_eq!(rig.call("TaggingReport", json!({}))["tagging"], "on");

    let again = rig.call("SetTagging", json!({ "on": true }));
    assert_eq!(again["edits"], Value::Null);
    assert_eq!(again["snapshot"], Value::Null);
    let kept = rig
        .call("ListVersions", json!({}))
        .as_array()
        .unwrap()
        .len();
    assert_eq!(kept, versions.as_array().unwrap().len());

    let off = rig.call("SetTagging", json!({ "on": false }));
    assert_eq!(
        off["edits"]["edits"],
        json!([{ "start": 0, "length": line.len(), "text": "" }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn tagging_is_switched_on_disk_in_a_main_file_that_isnt_shown_and_added_to_its_own_metadata()
{
    let main = "\\DocumentMetadata{lang=de}\r\n\\documentclass{article}\r\n\\begin{document}\r\n\\input{ch}\r\n\\end{document}\r\n";
    let rig = Rig::open(&[("main.tex", main), ("ch.tex", CHAPTER)]);
    rig.open_document("ch.tex");
    let on = rig.call("SetTagging", json!({ "on": true }));
    assert_eq!(on["edits"], Value::Null);
    assert_eq!(on["written"], json!([{ "file": "main.tex", "count": 1 }]));
    let tagged = main.replace("{lang=de}", "{tagging=on, lang=de}");
    assert_eq!(rig.read("main.tex"), tagged);
    rig.call("SetTagging", json!({ "on": false }));
    assert_eq!(rig.read("main.tex"), main);
}

#[tokio::test(flavor = "multi_thread")]
async fn tagging_isnt_switched_where_the_main_file_sets_it_its_own_way_or_has_no_class() {
    let own = "\\DocumentMetadata{testphase=phase-III}\n\\documentclass{article}\n";
    let rig = Rig::open(&[("main.tex", own), ("part.tex", "\\section{Part}\n")]);
    assert_eq!(rig.call("TaggingReport", json!({}))["tagging"], "ownKeys");
    for on in [true, false] {
        rig.refuses("SetTagging", json!({ "on": on }), ErrorKind::Conflict);
    }
    rig.set(json!({ "mainFile": "part.tex" }));
    rig.refuses("SetTagging", json!({ "on": true }), ErrorKind::Conflict);
    assert_eq!(rig.read("main.tex"), own);
    let versions = rig.call("ListVersions", json!({}));
    let reasons = versions.as_array().unwrap().iter();
    assert!(
        reasons
            .clone()
            .all(|version| version["reason"] != "tagging"),
        "{versions}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tagging_report_lists_unsupported_packages_and_graphics_without_alternative_text() {
    let main = "\\DocumentMetadata{tagging=on}\n\\documentclass{article}\n\\usepackage{graphicx}\n\\usepackage{caption}\n\\begin{document}\n\\includegraphics{a}\n\\input{ch}\n\\end{document}\n";
    let ch = "\\includegraphics[alt={A cat}]{b}\n\\begin{tikzpicture}\n\\end{tikzpicture}\n";
    let rig = Rig::open(&[("main.tex", main), ("ch.tex", ch)]);
    let doc = rig.open_document("main.tex");
    let report = rig.call("TaggingReport", json!({}));
    assert_eq!(report["tagging"], "on");
    assert_eq!(report["problems"], json!([]));
    let caption = json!({ "name": "caption", "status": "currentlyIncompatible", "file": "main.tex", "line": 4 });
    assert_eq!(report["packages"], json!([caption]));
    assert_eq!(
        report["figures"],
        json!([
            { "kind": "image", "file": "main.tex", "line": 6 },
            { "kind": "tikz", "file": "ch.tex", "line": 2 },
        ])
    );
    assert_eq!(report["listRead"], "2026-12-10");

    // The report reads the editor's text, so an edit not yet saved counts.
    let at = main.find("{a}").unwrap() as u32;
    doc.edit(at, 0, "[alt={A dog}]", None, false);
    rig.set(json!({ "engine": "xelatex" }));
    let report = rig.call("TaggingReport", json!({}));
    assert_eq!(names(&report["figures"], "file"), ["ch.tex"]);
    assert_eq!(names(&report["problems"], "id"), ["engine_cant_tag"]);
}
