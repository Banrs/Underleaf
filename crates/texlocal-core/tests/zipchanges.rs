mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use common::{Asks, Refused, Rig, Trashed, changed_lines, names, write_zip};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

const MAIN: &str = "\\documentclass{article}\n\\begin{document}\n\\input{ch}\n\\end{document}\n";
const CHAPTER: &str = "\\section{Chapter}\nwords about a cat\n";
const THEIRS: &str = "\\section{Chapter}\nwords about a dog\nand a line more\n";

fn project() -> Rig {
    Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER)])
}

/// A zip outside the project, and what comparing it with the project answered.
struct Zip<'a> {
    rig: &'a Rig,
    path: PathBuf,
    compared: Value,
}

impl<'a> Zip<'a> {
    fn of<T: AsRef<[u8]>>(rig: &'a Rig, files: &[(&str, T)]) -> Self {
        let path = rig.library.path("Paper.zip");
        write_zip(&path, files);
        Self::at(rig, path)
    }

    fn at(rig: &'a Rig, path: PathBuf) -> Self {
        let compared = rig.call("CompareZip", json!({ "zip": path }));
        Self {
            rig,
            path,
            compared,
        }
    }

    /// Each file that differs as "path change", with what keeps its lines from being shown.
    fn changes(&self) -> Vec<String> {
        let files = self.compared["files"].as_array().unwrap().iter();
        let change = |file: &Value| {
            let marks = [("binary", " binary"), ("tooLarge", " large")];
            let marks = marks.map(|(key, mark)| if file[key] == true { mark } else { "" });
            let (path, change) = (file["path"].as_str().unwrap(), file["change"].as_str());
            format!("{path} {}{}", change.unwrap(), marks.concat())
        };
        files.map(change).collect()
    }

    fn diff(&self, path: &str) -> Result<Vec<String>, Refused> {
        let asked = json!({ "zip": self.path, "path": path });
        let rows = self.rig.ask("ZipDiff", asked);
        rows.map(|rows| changed_lines(&rows))
    }

    fn accept(&self, paths: &[&str]) -> Result<Value, Refused> {
        let compared = &self.compared["compared"];
        let args = json!({ "zip": self.path, "paths": paths, "compared": compared });
        self.rig.ask("AcceptZip", args)
    }

    #[track_caller]
    fn refuses(&self, paths: &[&str], kind: ErrorKind, id: &str) {
        let refused = self.accept(paths).unwrap_err();
        assert_eq!(refused.kind_and_id(), (kind, id), "{paths:?}");
    }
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
    let refs = ("refs.bib", "@book{a}\n");
    let mine = ("mine.tex", "mine\n");
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER), refs, mine]);
    let before = rig.versions().len();
    let new = ("figs/new.tex", "new\n");
    let zip = Zip::of(&rig, &[("main.tex", MAIN), ("ch.tex", THEIRS), refs, new]);
    let changes = ["ch.tex changed", "figs/new.tex added", "mine.tex missing"];
    assert_eq!(zip.changes(), changes);
    assert_eq!(zip.compared["same"], 2);
    assert_eq!(zip.compared["sameProject"], true);
    let again = Zip::at(&rig, zip.path.clone());
    assert_eq!(again.compared["compared"], zip.compared["compared"]);

    let chapter = [
        "-words about a cat",
        "+words about a dog",
        "+and a line more",
    ];
    assert_eq!(zip.diff("ch.tex").unwrap(), chapter);
    assert_eq!(zip.diff("figs/new.tex").unwrap(), ["+new"]);
    assert_eq!(zip.diff("mine.tex").unwrap(), ["-mine"]);
    let neither = zip.diff("nowhere.tex").unwrap_err();
    assert_eq!(neither.kind, ErrorKind::NotFound);

    assert_eq!(rig.read("ch.tex"), CHAPTER);
    assert_eq!(rig.read("mine.tex"), "mine\n");
    assert!(!rig.root().join("figs").exists());
    assert_eq!(rig.versions().len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_wraps_the_zip_and_line_endings_alone_are_no_change() {
    let rig = project();
    let files = [
        ("Paper/main.tex", MAIN.replace('\n', "\r\n")),
        ("Paper/ch.tex", CHAPTER.to_owned()),
        ("__MACOSX/Paper/._main.tex", "litter".to_owned()),
    ];
    let zip = Zip::of(&rig, &files);
    assert_eq!(zip.changes(), [""; 0]);
    assert_eq!(zip.compared["same"], 2);
    assert_eq!(zip.compared["sameProject"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn accepting_links_cannot_replace_the_zip_or_change_files_history_skips() {
    let rig = Rig::open(&[("main.tex", MAIN), ("build/main.pdf", "built")]);
    let root = rig.root();
    let settings = rig.read(".texlocal.json");
    let paths = ["Paper.zip", "copy.zip", "prefs.json", "linked/new.tex"];
    let path = root.join("Paper.zip");
    write_zip(&path, &paths.map(|path| (path, "replacement")));
    let packed = fs::read(&path).unwrap();
    symlink("Paper.zip", root.join("copy.zip")).unwrap();
    symlink(".texlocal.json", root.join("prefs.json")).unwrap();
    symlink("build", root.join("linked")).unwrap();
    let zip = Zip::at(&rig, path);
    for path in paths {
        zip.refuses(&[path], ErrorKind::Invalid, "no_zip_change");
    }
    assert_eq!(fs::read(&zip.path).unwrap(), packed);
    assert_eq!(rig.read(".texlocal.json"), settings);
    assert!(!root.join("build/new.tex").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_names_for_one_target_cannot_overwrite_one_another() {
    let rig = project();
    symlink("ch.tex", rig.root().join("copy.tex")).unwrap();
    let zip = Zip::of(&rig, &[("ch.tex", THEIRS), ("copy.tex", "another")]);
    let both = ["ch.tex", "copy.tex"];
    zip.refuses(&both, ErrorKind::Invalid, "no_zip_change");
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    zip.accept(&["copy.tex"]).unwrap();
    assert_eq!(rig.read("ch.tex"), "another");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_top_folder_stays_out_of_the_comparison() {
    let rig = Rig::open(&[("main.tex", MAIN)]);
    let zip = Zip::of(&rig, &[(".cache/main.tex", "ignored")]);
    assert_eq!(zip.changes(), [""; 0]);
    assert_eq!(zip.compared["sameProject"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_of_a_project_kept_in_one_folder_keeps_that_folder() {
    let rig = Rig::open(&[("paper/main.tex", MAIN), ("paper/ch.tex", CHAPTER)]);
    rig.set(json!({ "mainFile": "paper/main.tex" }));
    let zip = Zip::of(&rig, &[("paper/main.tex", MAIN), ("paper/ch.tex", THEIRS)]);
    assert_eq!(zip.changes(), ["paper/ch.tex changed"]);
    assert_eq!(zip.compared["same"], 1);
    assert_eq!(zip.compared["sameProject"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_or_large_file_is_listed_but_its_lines_are_refused() {
    let large = "a line of a large file\n".repeat(50_000);
    let main = ("main.tex", MAIN);
    let rig = Rig::open(&[main, ("fig.png", "\0PNG one"), ("data.csv", &large)]);
    let larger = format!("{large}more\n");
    let files = [main, ("fig.png", "\0PNG two"), ("data.csv", &larger)];
    let zip = Zip::of(&rig, &files);
    let changes = ["data.csv changed large", "fig.png changed binary"];
    assert_eq!(zip.changes(), changes);
    for (path, id) in [("fig.png", "not_text"), ("data.csv", "too_large")] {
        let refused = zip.diff(path).unwrap_err();
        assert_eq!(refused.kind_and_id(), (ErrorKind::Invalid, id));
    }
    let taken = zip.accept(&["fig.png"]).unwrap();
    assert_eq!(names(&taken["written"], "file"), ["fig.png"]);
    assert_eq!(rig.read("fig.png"), "\0PNG two");
}

#[tokio::test(flavor = "multi_thread")]
async fn unsaved_edits_count_as_the_projects_side() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.compose(true);
    doc.edit(0, 0, "% typed\n", None, false);
    let zip = Zip::of(&rig, &[("main.tex", MAIN), ("ch.tex", CHAPTER)]);
    assert_eq!(zip.changes(), ["ch.tex changed"]);
    assert_eq!(zip.diff("ch.tex").unwrap(), ["-% typed"]);
    let typed = format!("% typed\n{CHAPTER}");
    let zip = Zip::of(&rig, &[("main.tex", MAIN), ("ch.tex", &typed)]);
    assert_eq!(zip.changes(), [""; 0]);
    assert_eq!(zip.compared["same"], 2);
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
    let rig = Rig::open(&files);
    let before = rig.versions().len();
    let files = [
        ("main.tex", MAIN),
        ("ch.tex", THEIRS),
        ("refs.bib", "@book{a}\n@book{b}\n"),
        ("notes.tex", "theirs\n"),
        ("sections/new.tex", "new\r\n"),
    ];
    let zip = Zip::of(&rig, &files);
    let mut chosen = ["ch.tex", "refs.bib", "sections/new.tex", gone.as_str()];
    let taken = zip.accept(&chosen).unwrap();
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
    chosen.sort();
    assert_eq!(written, chosen);
    assert_eq!(taken["edits"], Value::Null);
    rig.section("tree", |tree| {
        let tree = tree.to_string();
        tree.contains("sections") && !tree.contains(&gone)
    });

    let saved = rig.versions();
    assert_eq!(saved.len(), before + 1);
    assert_eq!(saved[0]["id"], taken["snapshot"]);
    assert_eq!(saved[0]["reason"], "zipChanges");
    assert_eq!(saved[0]["reasonTitle"], "Before Changes from a Zip");
    let again = Zip::at(&rig, zip.path);
    assert_eq!(again.changes(), ["notes.tex changed"]);

    rig.call("RestoreVersion", json!({ "id": taken["snapshot"] }));
    assert_eq!(rig.read("main.tex"), MAIN);
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    assert_eq!(rig.read("refs.bib"), "@book{a}\r\n");
    assert_eq!(rig.read(&gone), "only here\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shown_document_takes_an_accepted_change_as_an_edit_over_its_saved_edits() {
    let rig = project();
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "% typed\n", None, false);
    let theirs = MAIN.replace("\\input{ch}", "\\input{ch}\n\\input{more}");
    let zip = Zip::of(&rig, &[("main.tex", &*theirs), ("ch.tex", CHAPTER)]);
    let taken = zip.accept(&["main.tex"]).unwrap();
    assert_eq!(taken["edits"]["path"], "main.tex");
    assert_eq!(taken["written"], json!([]));
    assert_eq!(taken["edits"]["version"], doc.version());
    assert_eq!(rig.read("main.tex"), format!("% typed\n{MAIN}"));
    common::apply(&doc, &taken["edits"]["edits"][0]);
    assert_eq!(doc.with(|source| source.text()), theirs);
    let kept = json!({ "id": taken["snapshot"], "path": "main.tex" });
    let kept = rig.call("CompareVersion", kept);
    assert_eq!(changed_lines(&kept), ["-% typed", "+\\input{more}"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_that_changed_since_it_was_compared_is_refused_and_changes_nothing() {
    let rig = project();
    let before = rig.versions().len();
    let main = ("main.tex", MAIN);
    let zip = Zip::of(&rig, &[main, ("ch.tex", THEIRS)]);
    write_zip(&zip.path, &[main, ("ch.tex", "another text\n")]);
    zip.refuses(&["ch.tex"], ErrorKind::Conflict, "zip_changed");
    let more = [main, ("ch.tex", THEIRS), ("more.tex", "more\n")];
    write_zip(&zip.path, &more);
    zip.refuses(&["ch.tex"], ErrorKind::Conflict, "zip_changed");
    fs::write(&zip.path, "not a zip").unwrap();
    zip.refuses(&["ch.tex"], ErrorKind::Invalid, "not_a_zip");
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    assert_eq!(rig.versions().len(), before);

    // Packed again with the same files, it is still what was compared.
    write_zip(&zip.path, &[("ch.tex", THEIRS), main]);
    zip.accept(&["ch.tex"]).unwrap();
    assert_eq!(rig.read("ch.tex"), THEIRS);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_main_file_and_texlocals_own_files_stay_whatever_a_zip_holds() {
    let built = ("build/main.pdf", "built");
    let rig = Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER), built]);
    let settings = rig.read(".texlocal.json");
    let files = [
        ("ch.tex", THEIRS),
        (".texlocal.json", "{\"mainFile\":\"ch.tex\"}"),
        (".texlocal-history/working.json", "{}"),
        (".latexmkrc", "$pdf_mode = 1;"),
        ("build/main.pdf", "theirs"),
        ("sub/.hidden/a.tex", "a"),
    ];
    let zip = Zip::of(&rig, &files);
    assert_eq!(zip.changes(), ["ch.tex changed"]);
    assert_eq!(zip.compared["sameProject"], false);
    for path in [
        "main.tex",
        "build/main.pdf",
        ".latexmkrc",
        ".texlocal-history/working.json",
    ] {
        zip.refuses(&[path, "ch.tex"], ErrorKind::Invalid, "no_zip_change");
    }
    let reserved = zip.accept(&[".texlocal.json"]);
    assert_eq!(reserved.unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(rig.read("main.tex"), MAIN);
    assert_eq!(rig.read("ch.tex"), CHAPTER);
    assert_eq!(rig.read(".texlocal.json"), settings);
    assert_eq!(rig.read("build/main.pdf"), "built");
    assert!(!rig.root().join(".latexmkrc").exists() && !rig.root().join("sub").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_would_leave_the_project_is_left_out_or_refused() {
    let (main, chapter) = (("main.tex", MAIN), ("ch.tex", CHAPTER));
    let rig = Rig::open(&[main, chapter, ("mine.tex", "mine\n")]);
    let outside = rig.library.path("outside");
    common::write(&outside, &[("theirs.tex", "outside\n")]);
    symlink(&outside, rig.root().join("linked")).unwrap();
    let files = [
        main,
        chapter,
        ("../escape.tex", "x"),
        ("sub/../../escape.tex", "x"),
        ("/escape.tex", "x"),
        ("linked/new.tex", "x"),
    ];
    let zip = Zip::of(&rig, &files);
    let listed = [
        "linked/new.tex added",
        "linked/theirs.tex missing",
        "mine.tex missing",
    ];
    assert_eq!(zip.changes(), listed);
    for path in ["linked/new.tex", "linked/theirs.tex"] {
        zip.refuses(&[path, "mine.tex"], ErrorKind::Invalid, "zip_leads_out");
        assert_eq!(rig.read("mine.tex"), "mine\n", "{path}");
    }
    for path in ["../escape.tex", "sub/../../escape.tex", "/escape.tex"] {
        let accepted = zip.accept(&[path]).unwrap_err();
        let compared = zip.diff(path).unwrap_err();
        let refused = [accepted.kind, compared.kind];
        assert_eq!(refused, [ErrorKind::Invalid; 2], "{path}");
    }
    let theirs = fs::read_to_string(outside.join("theirs.tex")).unwrap();
    assert_eq!(theirs, "outside\n");
    assert!(!outside.join("new.tex").exists());
    // The editor receives an edit directly for an open file. It has the same project boundary.
    let doc = rig.open_document("linked/theirs.tex");
    let zip = Zip::of(&rig, &[main, ("linked/theirs.tex", "new\n")]);
    zip.refuses(&["linked/theirs.tex"], ErrorKind::Invalid, "zip_leads_out");
    assert_eq!(doc.with(|source| source.text()), "outside\n");
    for folder in [rig.root(), rig.library.path("")] {
        assert!(!folder.join("escape.tex").exists(), "{folder:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_refused_a_zips_changes() {
    let rig = project();
    let Zip { path, compared, .. } = Zip::of(&rig, &[("main.tex", MAIN), ("ch.tex", THEIRS)]);
    let accept = json!({ "zip": path, "paths": ["ch.tex"], "compared": compared["compared"] });
    for (command, args) in [
        ("CompareZip", json!({ "zip": path })),
        ("ZipDiff", json!({ "zip": path, "path": "ch.tex" })),
        ("AcceptZip", accept),
    ] {
        let refused = rig.agent().refusal(command, args);
        assert_eq!(refused.id(), "zip_not_for_agents", "{command}");
    }
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_would_prevent_restoring_the_original_is_refused() {
    let main = ("main.tex", MAIN);
    let rig = Rig::open(&[main, ("plot.pdf", "original")]);
    let large = "a".repeat((20 << 20) + 1);
    let zip = Zip::of(&rig, &[main, ("plot.pdf", &large)]);
    zip.refuses(&["plot.pdf"], ErrorKind::Invalid, "too_large_to_keep");
    assert_eq!(rig.read("plot.pdf"), "original");
    fs::write(rig.root().join("plot.pdf"), &large).unwrap();
    let zip = Zip::of(&rig, &[main]);
    zip.refuses(&["plot.pdf"], ErrorKind::Invalid, "too_large_to_keep");
    assert!(rig.root().join("plot.pdf").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_document_never_receives_a_lossy_zip_edit() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    for bytes in [b"caf\xe9\n", b"abc\0d"] {
        let zip = Zip::of(&rig, &[("ch.tex", bytes)]);
        zip.refuses(&["ch.tex"], ErrorKind::Invalid, "not_text");
        assert_eq!(doc.with(|s| s.text()), CHAPTER);
    }
}
