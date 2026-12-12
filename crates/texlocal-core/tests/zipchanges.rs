mod common;

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use common::{Refused, Rig, SESSION, Trashed, names};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

const MAIN: &str = "\\documentclass{article}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
const CHAPTER: &str = "\\section{Chapter}\nwords about a cat\n";
const THEIRS: &str = "\\section{Chapter}\nwords about a dog\nand a line more\n";

/// Writes a zip of `files` outside the project, each under the name it has in the zip.
fn zipped(rig: &Rig, files: &[(&str, &str)]) -> PathBuf {
    let path = rig.library.path("Paper.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    for (entry, text) in files {
        zip.start_file(*entry, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    path
}

/// Each file that differs as "path change", with what keeps its lines from being shown.
fn changes(compared: &Value) -> Vec<String> {
    let files = compared["files"].as_array().unwrap().iter();
    let change = |file: &Value| {
        let marks = [("binary", " binary"), ("tooLarge", " large")];
        let marks = marks.map(|(key, mark)| if file[key] == true { mark } else { "" });
        let (path, change) = (file["path"].as_str().unwrap(), file["change"].as_str());
        format!("{path} {}{}", change.unwrap(), marks.concat())
    };
    files.map(change).collect()
}

fn accept(rig: &Rig, zip: &PathBuf, paths: &[&str], compared: &Value) -> Result<Value, Refused> {
    let args = json!({ "zip": zip, "paths": paths, "compared": compared["compared"] });
    rig.reply(rig.send(SESSION, "AcceptZip", args))
}

fn refused(result: Result<Value, Refused>) -> (ErrorKind, String) {
    let refused = result.unwrap_err();
    (
        refused.kind,
        refused.message["id"].as_str().unwrap().to_owned(),
    )
}

fn versions(rig: &Rig) -> Vec<Value> {
    rig.call("ListVersions", json!({}))
        .as_array()
        .unwrap()
        .clone()
}

fn rows(diff: &Value, kind: &str) -> Vec<String> {
    let rows = diff.as_array().unwrap().iter();
    let rows = rows.filter(|row| row["type"] == kind);
    rows.map(|row| row["value"].as_str().unwrap().to_owned())
        .collect()
}

/// Where the Trash keeps a file of this name once it's moved there, and the record it keeps of it, if it keeps one.
fn in_trash(name: &str) -> (PathBuf, Option<PathBuf>) {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    if cfg!(target_os = "macos") {
        return (home.join(".Trash").join(name), None);
    }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.filter(|data| data.is_absolute());
    let trash = data
        .unwrap_or_else(|| home.join(".local/share"))
        .join("Trash");
    let record = trash.join("info").join(format!("{name}.trashinfo"));
    (trash.join("files").join(name), Some(record))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_is_compared_with_the_project_file_by_file_and_nothing_is_written() {
    let files = [
        ("main.tex", MAIN),
        ("ch.tex", CHAPTER),
        ("refs.bib", "@book{a}\n"),
        ("mine.tex", "mine\n"),
    ];
    let rig = Rig::open(&files).await;
    let before = versions(&rig).len();
    let zip = zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("ch.tex", THEIRS),
            ("refs.bib", "@book{a}\n"),
            ("figs/new.tex", "new\n"),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!(
        changes(&compared),
        ["ch.tex changed", "figs/new.tex added", "mine.tex missing"]
    );
    assert_eq!(
        (&compared["same"], &compared["sameProject"]),
        (&json!(2), &json!(true))
    );
    assert_eq!(
        rig.call("CompareZip", json!({ "zip": zip }))["compared"],
        compared["compared"]
    );

    let diff = rig.call("ZipDiff", json!({ "zip": zip, "path": "ch.tex" }));
    assert_eq!(rows(&diff, "removed"), ["words about a cat"]);
    assert_eq!(
        rows(&diff, "added"),
        ["words about a dog", "and a line more"]
    );
    let added = rig.call("ZipDiff", json!({ "zip": zip, "path": "figs/new.tex" }));
    assert_eq!(
        (rows(&added, "added"), rows(&added, "removed").len()),
        (vec!["new".to_owned()], 0)
    );
    let missing = rig.call("ZipDiff", json!({ "zip": zip, "path": "mine.tex" }));
    assert_eq!(
        (rows(&missing, "removed"), rows(&missing, "added").len()),
        (vec!["mine".to_owned()], 0)
    );
    let neither = rig.refuse("ZipDiff", json!({ "zip": zip, "path": "nowhere.tex" }));
    assert_eq!(neither, ErrorKind::NotFound);

    assert_eq!(
        (rig.read("ch.tex"), rig.read("mine.tex")),
        (CHAPTER.to_owned(), "mine\n".to_owned())
    );
    assert!(!rig.root().join("figs").exists());
    assert_eq!(versions(&rig).len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_wraps_the_zip_and_line_endings_alone_are_no_change() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let zip = zipped(
        &rig,
        &[
            ("Paper/main.tex", &MAIN.replace('\n', "\r\n")),
            ("Paper/ch.tex", CHAPTER),
            ("__MACOSX/Paper/._main.tex", "litter"),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!((changes(&compared), &compared["same"]), (vec![], &json!(2)));
    assert_eq!(compared["sameProject"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_in_the_project_cannot_replace_itself() {
    let rig = Rig::open(&[("main.tex", MAIN)]).await;
    let zip = rig.root().join("Paper.zip");
    let packed = zipped(&rig, &[("main.tex", MAIN), ("Paper.zip", "replacement")]);
    fs::copy(&packed, &zip).unwrap();
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert!(changes(&compared).is_empty());
    let taken = accept(&rig, &zip, &["Paper.zip"], &compared);
    assert_eq!(refused(taken).1, "no_zip_change");
    assert_eq!(fs::read(zip).unwrap(), fs::read(packed).unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_links_cannot_replace_the_zip_or_change_files_history_skips() {
    use std::os::unix::fs::symlink;

    let rig = Rig::open(&[("main.tex", MAIN), ("build/main.pdf", "built")]).await;
    let root = rig.root();
    let settings = rig.read(".texlocal.json");
    let zip = root.join("Paper.zip");
    let paths = ["copy.zip", "prefs.json", "linked/new.tex"];
    let packed = zipped(&rig, &paths.map(|path| (path, "replacement")));
    fs::copy(&packed, &zip).unwrap();
    symlink("Paper.zip", root.join("copy.zip")).unwrap();
    symlink(".texlocal.json", root.join("prefs.json")).unwrap();
    symlink("build", root.join("linked")).unwrap();
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    for path in paths {
        let taken = accept(&rig, &zip, &[path], &compared);
        assert_eq!(refused(taken).1, "no_zip_change", "{path}");
    }
    assert_eq!(fs::read(zip).unwrap(), fs::read(packed).unwrap());
    assert_eq!(rig.read(".texlocal.json"), settings);
    assert!(!root.join("build/new.tex").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_names_for_one_target_cannot_overwrite_one_another() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    std::os::unix::fs::symlink("ch.tex", rig.root().join("copy.tex")).unwrap();
    let zip = zipped(&rig, &[("ch.tex", THEIRS), ("copy.tex", "another")]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    let both = accept(&rig, &zip, &["ch.tex", "copy.tex"], &compared);
    assert_eq!(refused(both).1, "no_zip_change");
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    accept(&rig, &zip, &["copy.tex"], &compared).unwrap();
    assert_eq!(rig.read("ch.tex"), "another");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_top_folder_stays_out_of_the_comparison() {
    let rig = Rig::open(&[("main.tex", MAIN)]).await;
    let zip = zipped(&rig, &[(".cache/main.tex", "ignored")]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert!(changes(&compared).is_empty());
    assert_eq!(compared["sameProject"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_of_a_project_kept_in_one_folder_keeps_that_folder() {
    let rig = Rig::open(&[("paper/main.tex", MAIN), ("paper/ch.tex", CHAPTER)]).await;
    rig.call(
        "SetSettings",
        json!({ "patch": { "mainFile": "paper/main.tex" } }),
    );
    let zip = zipped(&rig, &[("paper/main.tex", MAIN), ("paper/ch.tex", THEIRS)]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!(changes(&compared), ["paper/ch.tex changed"]);
    assert_eq!(
        (&compared["same"], &compared["sameProject"]),
        (&json!(1), &json!(true))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_or_large_file_is_listed_but_its_lines_are_refused() {
    let large = "a line of a large file\n".repeat(50_000);
    let rig = Rig::open(&[
        ("main.tex", MAIN),
        ("fig.png", "\0PNG one"),
        ("data.csv", &large),
    ])
    .await;
    let zip = zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("fig.png", "\0PNG two"),
            ("data.csv", &format!("{large}more\n")),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!(
        changes(&compared),
        ["data.csv changed large", "fig.png changed binary"]
    );
    for (path, id) in [("fig.png", "not_text"), ("data.csv", "too_large")] {
        let diff = rig.reply(rig.send(SESSION, "ZipDiff", json!({ "zip": zip, "path": path })));
        assert_eq!(refused(diff), (ErrorKind::Invalid, id.to_owned()));
    }
    let taken = accept(&rig, &zip, &["fig.png"], &compared).unwrap();
    assert_eq!(names(&taken["written"], "file"), ["fig.png"]);
    assert_eq!(fs::read(rig.root().join("fig.png")).unwrap(), b"\0PNG two");
}

#[tokio::test(flavor = "multi_thread")]
async fn unsaved_edits_count_as_the_projects_side() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let doc = rig.open_document("ch.tex");
    doc.compose(true);
    doc.edit(0, 0, "% typed\n", None, false);
    let on_disk = zipped(&rig, &[("main.tex", MAIN), ("ch.tex", CHAPTER)]);
    let compared = rig.call("CompareZip", json!({ "zip": on_disk }));
    assert_eq!(changes(&compared), ["ch.tex changed"]);
    let diff = rig.call("ZipDiff", json!({ "zip": on_disk, "path": "ch.tex" }));
    assert_eq!(
        (rows(&diff, "removed"), rows(&diff, "added").len()),
        (vec!["% typed".to_owned()], 0)
    );
    let typed = zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("ch.tex", &format!("% typed\n{CHAPTER}")),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": typed }));
    assert_eq!((changes(&compared), &compared["same"]), (vec![], &json!(2)));
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn accepted_files_are_written_and_one_the_zip_lacks_goes_to_the_trash_after_one_version() {
    let nanos = std::time::UNIX_EPOCH.elapsed().unwrap().subsec_nanos();
    let gone = format!("gone-{}-{nanos}.tex", std::process::id());
    let files = [
        ("main.tex", MAIN),
        ("ch.tex", CHAPTER),
        ("refs.bib", "@book{a}\r\n"),
        ("notes.tex", "mine\n"),
        (gone.as_str(), "only here\n"),
    ];
    let rig = Rig::open(&files).await;
    let before = versions(&rig).len();
    let zip = zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("ch.tex", THEIRS),
            ("refs.bib", "@book{a}\n@book{b}\n"),
            ("notes.tex", "theirs\n"),
            ("sections/new.tex", "new\r\n"),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    let chosen = ["ch.tex", "refs.bib", "sections/new.tex", gone.as_str()];
    let taken = accept(&rig, &zip, &chosen, &compared).unwrap();
    let (trashed, record) = in_trash(&gone);
    let _trashed = (Trashed(trashed.clone()), record.map(Trashed));

    assert_eq!(rig.read("ch.tex"), THEIRS);
    assert_eq!(rig.read("refs.bib"), "@book{a}\r\n@book{b}\r\n");
    assert_eq!(rig.read("sections/new.tex"), "new\r\n");
    assert_eq!(rig.read("notes.tex"), "mine\n");
    assert!(!rig.root().join(&gone).exists());
    assert_eq!(fs::read_to_string(&trashed).unwrap(), "only here\n");
    let mut written = names(&taken["written"], "file");
    written.sort();
    let mut expected = chosen.map(str::to_owned);
    expected.sort();
    assert_eq!(
        (written, &taken["edits"]),
        (expected.to_vec(), &Value::Null)
    );
    rig.section("tree", |tree| {
        let tree = tree.to_string();
        tree.contains("sections") && !tree.contains(&gone)
    });

    let saved = versions(&rig);
    assert_eq!(saved.len(), before + 1);
    assert_eq!(
        (&saved[0]["id"], &saved[0]["reason"]),
        (&taken["snapshot"], &json!("zipChanges"))
    );
    assert_eq!(saved[0]["reasonTitle"], "Before Changes from a Zip");
    let again = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!(changes(&again), ["notes.tex changed"]);

    rig.call("RestoreVersion", json!({ "id": taken["snapshot"] }));
    assert_eq!(
        (rig.read("main.tex"), rig.read("ch.tex")),
        (MAIN.to_owned(), CHAPTER.to_owned())
    );
    assert_eq!(
        (rig.read("refs.bib"), rig.read(&gone)),
        ("@book{a}\r\n".to_owned(), "only here\n".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shown_document_takes_an_accepted_change_as_an_edit_over_its_saved_edits() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "% typed\n", None, false);
    let theirs = MAIN.replace("\\input{ch}", "\\input{ch}\n\\input{more}");
    let zip = zipped(&rig, &[("main.tex", &theirs), ("ch.tex", CHAPTER)]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    let taken = accept(&rig, &zip, &["main.tex"], &compared).unwrap();
    assert_eq!(
        (&taken["edits"]["path"], &taken["written"]),
        (&json!("main.tex"), &json!([]))
    );
    assert_eq!(taken["edits"]["version"], doc.version());
    assert_eq!(rig.read("main.tex"), format!("% typed\n{MAIN}"));
    let edit = &taken["edits"]["edits"][0];
    let at = |key: &str| edit[key].as_u64().unwrap() as u32;
    let text = edit["text"].as_str().unwrap();
    doc.edit(at("start"), at("length"), text, None, false);
    assert_eq!(doc.with(|source| source.text()), theirs);
    let kept = json!({ "id": taken["snapshot"], "path": "main.tex" });
    let kept = rig.call("CompareVersion", kept);
    assert_eq!(
        (rows(&kept, "removed"), rows(&kept, "added")),
        (vec!["% typed".to_owned()], vec!["\\input{more}".to_owned()])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_that_changed_since_it_was_compared_is_refused_and_changes_nothing() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let before = versions(&rig).len();
    let first = [("main.tex", MAIN), ("ch.tex", THEIRS)];
    let zip = zipped(&rig, &first);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    zipped(&rig, &[("main.tex", MAIN), ("ch.tex", "another text\n")]);
    let changed = (ErrorKind::Conflict, "zip_changed".to_owned());
    assert_eq!(refused(accept(&rig, &zip, &["ch.tex"], &compared)), changed);
    zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("ch.tex", THEIRS),
            ("more.tex", "more\n"),
        ],
    );
    assert_eq!(refused(accept(&rig, &zip, &["ch.tex"], &compared)), changed);
    fs::write(&zip, "not a zip").unwrap();
    let unread = (ErrorKind::Invalid, "not_a_zip".to_owned());
    assert_eq!(refused(accept(&rig, &zip, &["ch.tex"], &compared)), unread);
    assert_eq!(
        (rig.read("ch.tex"), versions(&rig).len()),
        (CHAPTER.to_owned(), before)
    );

    // Packed again with the same files, it is still what was compared.
    zipped(&rig, &[("ch.tex", THEIRS), ("main.tex", MAIN)]);
    accept(&rig, &zip, &["ch.tex"], &compared).unwrap();
    assert_eq!(rig.read("ch.tex"), THEIRS);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_main_file_and_texlocals_own_files_stay_whatever_a_zip_holds() {
    let rig = Rig::open(&[
        ("main.tex", MAIN),
        ("ch.tex", CHAPTER),
        ("build/main.pdf", "built"),
    ])
    .await;
    let settings = rig.read(".texlocal.json");
    let zip = zipped(
        &rig,
        &[
            ("ch.tex", THEIRS),
            (".texlocal.json", "{\"mainFile\":\"ch.tex\"}"),
            (".texlocal-history/working.json", "{}"),
            (".latexmkrc", "$pdf_mode = 1;"),
            ("build/main.pdf", "theirs"),
            ("sub/.hidden/a.tex", "a"),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    assert_eq!(changes(&compared), ["ch.tex changed"]);
    assert_eq!(compared["sameProject"], false);
    let unlisted = (ErrorKind::Invalid, "no_zip_change".to_owned());
    for path in [
        "main.tex",
        "build/main.pdf",
        ".latexmkrc",
        ".texlocal-history/working.json",
    ] {
        assert_eq!(
            refused(accept(&rig, &zip, &[path, "ch.tex"], &compared)),
            unlisted,
            "{path}"
        );
    }
    let reserved = accept(&rig, &zip, &[".texlocal.json"], &compared);
    assert_eq!(reserved.unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(
        (rig.read("main.tex"), rig.read("ch.tex")),
        (MAIN.to_owned(), CHAPTER.to_owned())
    );
    assert_eq!(
        (rig.read(".texlocal.json"), rig.read("build/main.pdf")),
        (settings, "built".to_owned())
    );
    assert!(!rig.root().join(".latexmkrc").exists() && !rig.root().join("sub").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_would_leave_the_project_is_left_out_or_refused() {
    let rig = Rig::open(&[
        ("main.tex", MAIN),
        ("ch.tex", CHAPTER),
        ("mine.tex", "mine\n"),
    ])
    .await;
    let outside = rig.library.path("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("theirs.tex"), "outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, rig.root().join("linked")).unwrap();
    let zip = zipped(
        &rig,
        &[
            ("main.tex", MAIN),
            ("ch.tex", CHAPTER),
            ("../escape.tex", "x"),
            ("sub/../../escape.tex", "x"),
            ("/escape.tex", "x"),
            ("linked/new.tex", "x"),
        ],
    );
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    let listed = [
        "linked/new.tex added",
        "linked/theirs.tex missing",
        "mine.tex missing",
    ];
    assert_eq!(changes(&compared), listed);
    let leads_out = (ErrorKind::Invalid, "zip_leads_out".to_owned());
    for path in ["linked/new.tex", "linked/theirs.tex"] {
        let taken = accept(&rig, &zip, &[path, "mine.tex"], &compared);
        assert_eq!(refused(taken), leads_out, "{path}");
        assert_eq!(rig.read("mine.tex"), "mine\n", "{path}");
    }
    for path in ["../escape.tex", "sub/../../escape.tex", "/escape.tex"] {
        let escapes = accept(&rig, &zip, &[path], &compared);
        assert_eq!(escapes.unwrap_err().kind, ErrorKind::Invalid, "{path}");
        let diff = rig.refuse("ZipDiff", json!({ "zip": zip, "path": path }));
        assert_eq!(diff, ErrorKind::Invalid, "{path}");
    }
    assert_eq!(
        fs::read_to_string(outside.join("theirs.tex")).unwrap(),
        "outside\n"
    );
    assert!(!outside.join("new.tex").exists());
    // The editor receives an edit directly for an open file. It has the same project boundary.
    let doc = rig.open_document("linked/theirs.tex");
    let zip = zipped(&rig, &[("main.tex", MAIN), ("linked/theirs.tex", "new\n")]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    let taken = accept(&rig, &zip, &["linked/theirs.tex"], &compared);
    assert_eq!(refused(taken), leads_out);
    assert_eq!(doc.with(|source| source.text()), "outside\n");
    for escaped in [
        rig.root().join("escape.tex"),
        rig.library.path("escape.tex"),
    ] {
        assert!(!escaped.exists(), "{escaped:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_refused_a_zips_changes() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let zip = zipped(&rig, &[("main.tex", MAIN), ("ch.tex", THEIRS)]);
    let compared = rig.call("CompareZip", json!({ "zip": zip }));
    for (command, args) in [
        ("CompareZip", json!({ "zip": zip })),
        ("ZipDiff", json!({ "zip": zip, "path": "ch.tex" })),
        (
            "AcceptZip",
            json!({ "zip": zip, "paths": ["ch.tex"], "compared": compared["compared"] }),
        ),
    ] {
        let refused = rig.sessions.ask(SESSION, command, args).await.unwrap_err();
        assert_eq!(refused.message.id, "zip_not_for_agents", "{command}");
    }
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_would_prevent_restoring_the_original_is_refused() {
    let rig = Rig::open(&[("main.tex", MAIN), ("plot.pdf", "original")]).await;
    let large = "a".repeat((20 << 20) + 1);
    let zip = zipped(&rig, &[("main.tex", MAIN), ("plot.pdf", &large)]);
    let compared = rig.call("CompareZip", json!({"zip":zip}));
    let taken = accept(&rig, &zip, &["plot.pdf"], &compared);
    assert_eq!(refused(taken).1, "too_large_to_keep");
    assert_eq!(rig.read("plot.pdf"), "original");
    fs::write(rig.root().join("plot.pdf"), &large).unwrap();
    let zip = zipped(&rig, &[("main.tex", MAIN)]);
    let compared = rig.call("CompareZip", json!({"zip":zip}));
    let taken = accept(&rig, &zip, &["plot.pdf"], &compared);
    assert_eq!(refused(taken).1, "too_large_to_keep");
    assert!(rig.root().join("plot.pdf").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_document_never_receives_a_lossy_zip_edit() {
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)]).await;
    let doc = rig.open_document("ch.tex");
    for bytes in [b"caf\xe9\n", b"abc\0d"] {
        let zip = rig.library.path("legacy.zip");
        let mut archive = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
        archive
            .start_file("ch.tex", zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(bytes).unwrap();
        archive.finish().unwrap();
        let compared = rig.call("CompareZip", json!({"zip":zip}));
        let taken = accept(&rig, &zip, &["ch.tex"], &compared);
        assert_eq!(refused(taken).1, "not_text");
        assert_eq!(doc.with(|s| s.text()), CHAPTER);
    }
}
