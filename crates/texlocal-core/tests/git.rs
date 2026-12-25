mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

use common::{Asks, Library, Rig, chmod, names, program, write};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

const MAIN: &str = "\\documentclass{article}\n\\begin{document}\nOne.\n\\end{document}\n";

/// Has git read `config` in the library's folder as the person's own, with an identity unless `anonymous`. The folder
/// must be outside any repository, or the project would be taken for one inside it.
fn configure(library: &Library, anonymous: bool) {
    let dir = library.dir.path();
    assert!(
        dir.ancestors().all(|dir| !dir.join(".git").exists()),
        "the temporary folder is outside any repository"
    );
    let config = library.path("gitconfig");
    let who = "[user]\n\tname = Tester\n\temail = tester@example.com\n";
    let who = if anonymous { "" } else { who };
    fs::write(&config, format!("{who}[init]\n\tdefaultBranch = main\n")).unwrap();
    library.service.use_git_config(config);
}

fn open(files: &[(&str, &str)]) -> Rig {
    Rig::open_with(files, |library| configure(library, false))
}

/// A project that is a repository of its own, with `files` in its first commit.
fn repository(files: &[(&str, &str)]) -> Rig {
    let rig = open(files);
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    rig
}

/// A folder a test runs git in to set things up, with the test's config only.
struct Folder {
    config: PathBuf,
    path: PathBuf,
}

impl Folder {
    fn of(library: &Library, path: impl Into<PathBuf>) -> Self {
        let (config, path) = (library.path("gitconfig"), path.into());
        fs::create_dir_all(&path).unwrap();
        Self { config, path }
    }

    /// Runs git with `args`, which are separated by spaces.
    #[track_caller]
    fn git(&self, args: &str) -> String {
        self.run(&args.split(' ').collect::<Vec<_>>())
    }

    #[track_caller]
    fn set(&self, key: &str, value: &str) {
        self.run(&["config", key, value]);
    }

    #[track_caller]
    fn run(&self, args: &[&str]) -> String {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let who = ["user.name=Other", "user.email=other@example.com"];
        let out = (command.env("GIT_CONFIG_GLOBAL", &self.config))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", who[0], "-c", who[1], "-C"])
            .arg(&self.path)
            .args(args)
            .output()
            .expect("git is installed");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {said}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, files: &[(&str, &str)]) {
        write(&self.path, files);
    }

    fn head(&self) -> String {
        self.git("rev-parse --short HEAD").trim().to_owned()
    }
}

/// The project's own folder.
fn root(rig: &Rig) -> Folder {
    Folder::of(&rig.library, rig.root())
}

/// The folder the project is in, as a repository of its own.
fn around(rig: &Rig) -> Folder {
    let around = Folder::of(&rig.library, rig.root().parent().unwrap());
    around.git("init --quiet");
    around
}

/// Each file as "path staged unstaged", with "path ← from" for a rename.
fn files(state: &Value) -> Vec<String> {
    let files = state["files"].as_array().unwrap().iter();
    let file = |file: &Value| {
        let [staged, unstaged] = ["staged", "unstaged"].map(|key| file[key].as_str());
        let from = file["from"].as_str().map(|from| format!(" ← {from}"));
        let (path, from) = (file["path"].as_str().unwrap(), from.unwrap_or_default());
        let (staged, unstaged) = (staged.unwrap_or("-"), unstaged.unwrap_or("-"));
        format!("{path}{from} {staged} {unstaged}")
    };
    files.map(file).collect()
}

fn status(rig: &Rig) -> Value {
    rig.call("GitStatus", json!({}))
}

fn stage(rig: &Rig, paths: &[&str]) -> Value {
    rig.call("GitStage", json!({ "paths": paths }))
}

fn commit(rig: &Rig, message: &str) -> Value {
    rig.call("GitCommit", json!({ "message": message }))
}

fn commit_all(rig: &Rig, message: &str) -> Value {
    let paths = names(&status(rig)["files"], "path");
    rig.call("GitStage", json!({ "paths": paths }));
    commit(rig, message)
}

/// A bare repository beside the project, which it pushes to as `origin`.
fn remote(rig: &Rig) {
    let remote = Folder::of(&rig.library, rig.library.path("remote.git"));
    remote.git("init --quiet --bare");
    root(rig).git(&format!("remote add origin {}", remote.path.display()));
}

/// Another clone of the remote, which commits `text` as `main.tex` and pushes it.
fn pushed_elsewhere(rig: &Rig, text: &str) {
    let other = Folder::of(&rig.library, rig.library.path("other"));
    if !other.path.join(".git").exists() {
        other.git("clone --quiet ../remote.git .");
    }
    other.git("pull --quiet --no-rebase");
    other.write(&[("main.tex", text)]);
    other.git("commit --quiet -am Theirs");
    other.git("push --quiet");
}

/// A command that leaves a file at the path it comes with when it runs.
fn leaves_a_mark(rig: &Rig) -> (PathBuf, String) {
    let marker = rig.library.path("marker");
    let touch = format!("touch '{}'", marker.display());
    (marker, touch)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_repository_lists_the_projects_files_and_keeps_texlocals_own_out() {
    let rig = open(&[("main.tex", MAIN), ("build/main.pdf", "pdf")]);
    assert_eq!(status(&rig)["repository"], false);
    let state = rig.call("GitInit", json!({}));
    assert_eq!(state["repository"], true);
    assert_eq!(state["branch"], "main");
    assert_eq!(files(&state), ["main.tex - untracked"]);
    let root = root(&rig);
    assert!(root.path.join(".texlocal-history").is_dir());
    assert!(root.path.join(".texlocal.json").is_file());
    // Git itself leaves them out too, and no file of the project changed.
    let listed = root.git("status --porcelain --untracked-files=all");
    assert_eq!(listed, "?? main.tex\n");
    status(&rig);
    assert_eq!(rig.read(".git/info/exclude").matches("/build/").count(), 1);
    let nothing = rig.refusal("GitCommit", json!({ "message": "First" }));
    assert_eq!(nothing.id(), "nothing_staged");
    let empty = rig.refusal("GitCommit", json!({ "message": "  " }));
    assert_eq!(empty.id(), "commit_needs_message");
    assert_eq!(commit_all(&rig, "First"), root.head());
    assert_eq!(status(&rig)["files"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_inside_a_larger_repository_lists_and_commits_only_its_own_files() {
    let rig = open(&[("main.tex", MAIN)]);
    let top = around(&rig);
    top.write(&[("beside.tex", "b\n")]);
    let state = status(&rig);
    assert_eq!(state["inside"], json!(top.path));
    assert_eq!(files(&state), ["main.tex - untracked"]);
    let exclude = fs::read_to_string(top.path.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains("/P/.texlocal.json\n"));
    commit_all(&rig, "First");
    assert_eq!(top.git("ls-files"), "P/main.tex\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_inside_a_larger_repository_takes_what_the_project_has_staged_and_leaves_the_rest_staged()
 {
    let rig = open(&[("main.tex", MAIN), ("old.tex", "old\n")]);
    let (root, top) = (root(&rig), around(&rig));
    let changed = || {
        let changed = top.git("status --porcelain --untracked-files=no");
        let mut changed: Vec<String> = changed.lines().map(str::to_owned).collect();
        changed.sort();
        changed
    };
    top.write(&[("beside.tex", "b\n")]);
    top.git("add -- beside.tex");

    let nothing = rig.refusal("GitCommit", json!({ "message": "None" }));
    assert_eq!(nothing.id(), "nothing_staged");
    stage(&rig, &["main.tex", "old.tex"]);
    assert_eq!(commit(&rig, "First"), top.head());
    let tree = || top.git("ls-tree -r --name-only HEAD");
    assert_eq!(tree(), "P/main.tex\nP/old.tex\n");
    assert_eq!(changed(), ["A  beside.tex"]);
    top.git("commit --quiet --message Beside");

    let (marker, touch) = leaves_a_mark(&rig);
    for hook in ["post-commit", "reference-transaction", "post-index-change"] {
        let hook = top.path.join(".git/hooks").join(hook);
        program(&hook, &format!("#!/bin/sh\n{touch}\n"));
    }
    // The person's own setting to sign commits, with a program of theirs that signs.
    let signs = "#!/bin/sh\ncat > /dev/null\necho '[GNUPG:] SIG_CREATED ' >&2\necho SIGNED\n";
    let signer = rig.library.path("signer");
    program(&signer, signs);
    let global = |key: &str, value: &str| top.run(&["config", "--global", key, value]);
    global("commit.gpgsign", "true");
    global("gpg.program", signer.to_str().unwrap());

    top.write(&[("beside.tex", "b\nmore\n"), ("other.txt", "o\n")]);
    top.git("add -- beside.tex other.txt");
    root.write(&[("main.tex", "staged\n"), ("new.tex", "new\n")]);
    fs::remove_file(root.path.join("old.tex")).unwrap();
    stage(&rig, &["main.tex", "new.tex", "old.tex"]);
    root.write(&[("main.tex", "staged\nand since\n")]);
    let before = top.git("rev-parse HEAD");
    // The test's own git runs the hooks.
    let _ = fs::remove_file(&marker);
    let second = commit(&rig, "Second\n\nWith more.");
    assert!(!marker.exists(), "no hook ran");

    assert_eq!(second, top.head());
    assert_eq!(top.git("rev-parse HEAD~1"), before);
    let differ = top.git("diff-tree --name-status -r HEAD~1 HEAD");
    assert_eq!(differ, "M\tP/main.tex\nA\tP/new.tex\nD\tP/old.tex\n");
    assert_eq!(top.git("cat-file blob HEAD:P/main.tex"), "staged\n");
    let left = [" M P/main.tex", "A  other.txt", "M  beside.tex"];
    assert_eq!(changed(), left);
    assert_eq!(files(&status(&rig)), ["main.tex - modified"]);
    let commit_text = top.git("cat-file commit HEAD");
    assert!(commit_text.ends_with("\n\nSecond\n\nWith more.\n"));
    assert!(commit_text.contains("\ngpgsig SIGNED\n"));
    assert!(commit_text.contains("\nauthor Tester <tester@example.com> "));
    assert_eq!(top.git("reflog --format=%gs -1"), "commit: Second\n");
    let left = fs::read_dir(top.path.join(".git")).unwrap();
    let left = left.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let left: Vec<_> = left.filter(|name| name.starts_with(".texlocal-")).collect();
    assert_eq!(left, [""; 0]);

    top.git("rm --cached --quiet -- P/main.tex P/new.tex");
    commit(&rig, "Third");
    assert_eq!(tree(), "beside.tex\n");
    assert_eq!(changed(), ["A  other.txt", "M  beside.tex"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_change_is_listed_staged_and_not() {
    let rig = repository(&[
        ("main.tex", MAIN),
        ("a.tex", "a\n"),
        ("gone.tex", "g\n"),
        ("old.tex", "o\n"),
    ]);
    let root = root(&rig);
    root.write(&[
        ("main.tex", "changed\n"),
        ("a.tex", "staged\n"),
        ("added.tex", "new\n"),
        ("extra.tex", "untracked\n"),
    ]);
    fs::remove_file(root.path.join("gone.tex")).unwrap();
    root.git("mv old.tex new.tex");
    stage(&rig, &["a.tex", "added.tex"]);
    let mut listed = files(&status(&rig));
    listed.sort();
    let expected = [
        "a.tex modified -",
        "added.tex added -",
        "extra.tex - untracked",
        "gone.tex - deleted",
        "main.tex - modified",
        "new.tex ← old.tex renamed -",
    ];
    assert_eq!(listed, expected);
    let unstage = |path: &str| files(&rig.call("GitUnstage", json!({ "paths": [path] })));
    assert!(unstage("a.tex").contains(&"a.tex - modified".to_owned()));
    // Both sides of the rename come out, so a commit can't take the deletion alone.
    let listed = unstage("new.tex");
    for side in ["old.tex - deleted", "new.tex - untracked"] {
        assert!(listed.contains(&side.to_owned()), "{listed:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_every_listed_file_passes_over_a_deletion_staged_already() {
    let rig = repository(&[("main.tex", MAIN), ("gone.tex", "g\n")]);
    root(&rig).git("rm --quiet gone.tex");
    root(&rig).write(&[("main.tex", "changed\n")]);
    let staged = ["gone.tex deleted -", "main.tex modified -"];
    for _ in 0..2 {
        assert_eq!(files(&stage(&rig, &["gone.tex", "main.tex"])), staged);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_diff_compares_the_commit_with_the_index_or_the_index_with_the_saved_file() {
    let rig = repository(&[("main.tex", "a\nb\n")]);
    // Unsaved edits are saved first, to stage and to compare.
    let doc = rig.open_document("main.tex");
    doc.edit(2, 1, "B", None, false);
    stage(&rig, &["main.tex"]);
    doc.edit(4, 0, "c\n", None, false);
    let diff = |staged: bool| rig.call("GitDiff", json!({ "path": "main.tex", "staged": staged }));
    let line = |kind: &str, text: &str| json!({ "type": kind, "value": text });
    let staged = [line("same", "a"), line("removed", "b"), line("added", "B")];
    assert_eq!(diff(true), json!(staged));
    let unstaged = [line("same", "a"), line("same", "B"), line("added", "c")];
    assert_eq!(diff(false), json!(unstaged));
    fs::write(rig.root().join("plot.png"), b"\x89PNG\0\0").unwrap();
    let binary = rig.refusal("GitDiff", json!({ "path": "plot.png", "staged": false }));
    assert_eq!(binary.id(), "not_text");
}

#[tokio::test(flavor = "multi_thread")]
async fn stage_and_unstage_only_touch_the_files_chosen_even_for_pattern_names() {
    let rig = open(&[("main.tex", MAIN), ("*.tex", "one\n")]);
    rig.call("GitInit", json!({}));
    let state = stage(&rig, &["*.tex"]);
    assert_eq!(files(&state), ["*.tex added -", "main.tex - untracked"]);
    stage(&rig, &["main.tex"]);
    for paths in [json!(["*.tex"]), json!([])] {
        let state = rig.call("GitUnstage", json!({ "paths": paths }));
        assert_eq!(files(&state), ["main.tex added -", "*.tex - untracked"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_discard_restores_a_file_whose_name_was_reused_and_forgets_a_new_one_already_removed() {
    let rig = repository(&[("main.tex", MAIN), ("ch.tex", "first\n")]);
    let root = root(&rig);
    root.git("rm --cached ch.tex");
    root.write(&[("ch.tex", "another\n"), ("new.tex", "new\n")]);
    stage(&rig, &["new.tex"]);
    fs::remove_file(root.path.join("new.tex")).unwrap();
    let discarded = rig.call("GitDiscard", json!({ "paths": ["ch.tex", "new.tex"] }));
    assert_eq!(files(&discarded), [""; 0]);
    assert_eq!(rig.read("ch.tex"), "first\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_conflict_compares_with_this_side_of_the_merge_and_is_discarded_to_it() {
    let rig = repository(&[("main.tex", "one\n"), ("gone.tex", "one\n")]);
    let root = root(&rig);
    root.git("checkout --quiet -b theirs");
    root.write(&[("main.tex", "theirs\n"), ("gone.tex", "theirs\n")]);
    root.git("commit --quiet -am Theirs");
    root.git("checkout --quiet main");
    root.write(&[("main.tex", "ours\n")]);
    root.git("rm --quiet gone.tex");
    root.git("commit --quiet -am Ours");
    root.git("branch --quiet --set-upstream-to theirs");
    rig.call("GitPull", json!({}));
    // Tracked without its content staged, which Git calls an intent to add.
    root.write(&[("new.tex", "new\n")]);
    root.git("add --intent-to-add new.tex");
    let mut listed = files(&status(&rig));
    listed.sort();
    let expected = [
        "gone.tex - conflicted",
        "main.tex - conflicted",
        "new.tex - added",
    ];
    assert_eq!(listed, expected);

    let diff = |staged: bool| rig.call("GitDiff", json!({ "path": "main.tex", "staged": staged }));
    let same = json!({ "type": "same", "value": "ours" });
    assert!(diff(false).as_array().unwrap().contains(&same));
    assert_eq!(diff(true), json!([]));

    let paths = json!({ "paths": ["main.tex", "gone.tex", "new.tex"] });
    let state = rig.call("GitDiscard", paths);
    assert_eq!(files(&state), [""; 0]);
    assert_eq!(rig.read("main.tex"), "ours\n");
    assert!(!root.path.join("gone.tex").exists() && !root.path.join("new.tex").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn discarded_changes_can_be_put_back_from_history() {
    let rig = repository(&[("main.tex", MAIN), ("ch.tex", "theirs\n")]);
    root(&rig).write(&[("ch.tex", "mine\n")]);
    stage(&rig, &["ch.tex"]);
    let state = rig.call("GitDiscard", json!({ "paths": ["ch.tex"] }));
    assert_eq!(state["files"], json!([]));
    assert_eq!(rig.read("ch.tex"), "theirs\n");
    let mut versions = rig.versions().into_iter();
    let before = versions.find(|version| version["reason"] == "discard");
    let before = before.unwrap();
    assert_eq!(before["reasonTitle"], "Before Discarding Changes");
    let restore = json!({ "id": before["id"], "paths": ["ch.tex"] });
    rig.call("RestoreVersion", restore);
    assert_eq!(rig.read("ch.tex"), "mine\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_without_an_identity_says_how_to_give_one() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| configure(library, true));
    rig.call("GitInit", json!({}));
    stage(&rig, &["main.tex"]);
    let refused = rig.refusal("GitCommit", json!({ "message": "First" }));
    let expected = (ErrorKind::Invalid, "git_no_identity");
    assert_eq!(refused.kind_and_id(), expected);
    assert!(refused.text().contains("git config --global user.name"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_reaches_the_open_document_and_a_conflict_is_left_to_resolve_or_abort() {
    let rig = repository(&[("main.tex", "one\n")]);
    remote(&rig);
    rig.call("GitPush", json!({}));
    assert_eq!(status(&rig)["upstream"], "origin/main");
    pushed_elsewhere(&rig, "two\n");
    let doc = rig.open_document("main.tex");
    let state = rig.call("GitPull", json!({}));
    assert_eq!((&state["files"], &state["behind"]), (&json!([]), &json!(0)));
    let reload = rig.event("reload", |reload| reload["path"] == "main.tex");
    common::apply(&doc, &reload["edits"][0]);
    assert_eq!(doc.with(|source| source.text()), "two\n");
    let mut versions = rig.versions().into_iter();
    assert!(versions.any(|version| version["reasonTitle"] == "Before a Pull"));

    pushed_elsewhere(&rig, "theirs\n");
    root(&rig).write(&[("main.tex", "ours\n")]);
    commit_all(&rig, "Ours");
    let rejected = rig.refusal("GitPush", json!({}));
    assert_eq!(rejected.id(), "push_rejected");
    let state = rig.call("GitPull", json!({}));
    let conflicted = rig.read("main.tex");
    assert!(conflicted.contains("<<<<<<<"));
    pushed_elsewhere(&rig, "theirs again\n");
    let again = rig.refusal("GitPull", json!({}));
    let expected = (ErrorKind::Conflict, "conflicts_left");
    assert_eq!(again.kind_and_id(), expected);
    assert_eq!(rig.read("main.tex"), conflicted);
    for state in [state, status(&rig)] {
        assert_eq!(state["merging"], true);
        assert_eq!(files(&state), ["main.tex - conflicted"]);
    }
    let state = rig.call("GitAbortMerge", json!({}));
    assert_eq!(state["merging"], false);
    assert_eq!(state["files"], json!([]));
    assert_eq!(rig.read("main.tex"), "ours\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_stopped_by_a_conflict_beside_the_project_names_the_file() {
    let rig = open(&[("main.tex", MAIN)]);
    let top = around(&rig);
    top.write(&[("beside.tex", "one\n")]);
    top.git("add beside.tex");
    top.git("commit --quiet -m First");
    let there = Folder::of(&rig.library, rig.library.path("there"));
    there.git("clone --quiet ../data .");
    for (folder, text) in [(&there, "theirs"), (&top, "ours")] {
        folder.write(&[("beside.tex", text)]);
        folder.git(&format!("commit --quiet -am {text}"));
    }
    top.git("remote add origin ../there");
    top.git("fetch --quiet origin");
    top.git("branch --quiet --set-upstream-to origin/main");
    let stopped = rig.refusal("GitPull", json!({}));
    let said = stopped.text();
    assert!(said.contains("Merge conflict in beside.tex"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clone_from_a_url_is_a_new_project_and_a_failed_one_leaves_nothing() {
    let library = Library::new();
    configure(&library, false);
    let source = Folder::of(&library, library.path("source"));
    source.write(&[("paper.tex", MAIN)]);
    source.git("init --quiet");
    source.git("add paper.tex");
    source.git("commit --quiet -m Paper");
    source.git("clone --quiet --bare . ../Paper.git");

    let url = library.path("Paper.git");
    let cloned = library.call("CloneProject", json!({ "url": url, "name": null }));
    assert_eq!(cloned["name"], "Paper");
    assert_eq!(cloned["mainFile"], "paper.tex");
    let root = library.project_root(cloned["id"].as_str().unwrap());
    let changed = Folder::of(&library, root).git("status --porcelain");
    assert_eq!(changed, "", "its settings are left out");

    let data = || fs::read_dir(library.path("data")).unwrap().count();
    let before = data();
    let missing = json!({ "url": library.path("Missing.git"), "name": "Missing" });
    library.refuses("CloneProject", missing, ErrorKind::Internal);
    let option = json!({ "url": "--upload-pack=touch marker", "name": null });
    library.refuses("CloneProject", option, ErrorKind::Invalid);
    assert_eq!(data(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repositorys_own_hooks_and_programs_dont_run() {
    let rig = open(&[("main.tex", MAIN)]);
    rig.call("GitInit", json!({}));
    let (root, (marker, touch)) = (root(&rig), leaves_a_mark(&rig));
    root.set("core.fsmonitor", &format!("{touch}; false"));
    let hook = root.path.join(".git/hooks/post-commit");
    program(&hook, &format!("#!/bin/sh\n{touch}\n"));
    commit_all(&rig, "First");
    assert!(!marker.exists(), "neither the monitor nor the hook ran");

    root.set("remote.origin.url", "ssh://example.invalid/paper.git");
    root.set("core.sshCommand", &touch);
    let expected = (ErrorKind::Denied, "git_runs_a_program");
    let refused = rig.refusal("GitPull", json!({}));
    assert_eq!(refused.kind_and_id(), expected);
    root.git("config --unset core.sshCommand");
    root.write(&[(".gitattributes", "* filter=mine\n")]);
    root.set("filter.mine.clean", &touch);
    let refused = rig.refusal("GitStage", json!({ "paths": ["main.tex"] }));
    assert_eq!(refused.kind_and_id(), expected);
    assert!(!marker.exists(), "the ssh command or the filter ran");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_that_cant_be_written_to_still_gives_its_status() {
    let rig = open(&[("main.tex", MAIN)]);
    let root = root(&rig);
    root.git("init --quiet");
    root.write(&[(".git/info/exclude", "")]);
    let exclude = root.path.join(".git/info/exclude");
    chmod(&exclude, 0o444);
    assert_eq!(status(&rig)["repository"], true);
    // Nor is a file elsewhere written to through a link.
    let elsewhere = rig.library.path("elsewhere");
    fs::write(&elsewhere, "kept").unwrap();
    fs::remove_file(&exclude).unwrap();
    symlink(&elsewhere, &exclude).unwrap();
    assert_eq!(status(&rig)["repository"], true);
    assert_eq!(fs::read_to_string(elsewhere).unwrap(), "kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submodules_own_programs_dont_run() {
    let rig = repository(&[("main.tex", MAIN)]);
    let (root, (marker, touch)) = (root(&rig), leaves_a_mark(&rig));
    let source = Folder::of(&rig.library, rig.library.path("source"));
    source.git("init --quiet");
    source.write(&[(".gitattributes", "* filter=mine\n"), ("a.txt", "one\n")]);
    source.git("add .");
    source.git("commit --quiet --message Sub");
    root.git("-c protocol.file.allow=always submodule --quiet add ../../source sub");
    let sub = Folder::of(&rig.library, rig.root().join("sub"));
    sub.git("commit --quiet --allow-empty --message Unpushed");
    root.git("add sub");
    root.git("commit --quiet --message With-sub");
    remote(&rig);
    sub.git("remote set-url origin ssh://example.invalid/sub");
    for key in ["filter.mine.clean", "filter.mine.smudge", "core.sshCommand"] {
        sub.set(key, &format!("{touch}; cat"));
    }
    root.set("submodule.recurse", "true");
    root.set("push.recurseSubmodules", "on-demand");
    sub.write(&[("a.txt", "two, longer\n")]);
    status(&rig);
    assert!(!marker.exists(), "the submodule's filter ran");
    rig.call("GitPush", json!({}));
    assert!(!marker.exists(), "the submodule's ssh command ran");

    // A merge to abort, for which Git puts files back.
    root.git("checkout --quiet --no-recurse-submodules -b theirs");
    root.write(&[("main.tex", "theirs\n")]);
    root.git("commit --quiet --message Theirs main.tex");
    root.git("checkout --quiet --no-recurse-submodules main");
    root.write(&[("main.tex", "ours\n")]);
    root.git("commit --quiet --message Ours main.tex");
    root.git("branch --quiet --set-upstream-to theirs");
    let _ = fs::remove_file(&marker);
    rig.call("GitPull", json!({}));
    rig.call("GitAbortMerge", json!({}));
    assert!(!marker.exists(), "the submodule's filter ran in an abort");
    assert_eq!(rig.read("sub/a.txt"), "two, longer\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_to_a_folder_runs_no_program_of_the_repository_there() {
    let rig = repository(&[("main.tex", MAIN)]);
    let (root, (marker, touch)) = (root(&rig), leaves_a_mark(&rig));
    let remote = Folder::of(&rig.library, rig.library.path("remote"));
    remote.git(&format!("clone --quiet {} .", root.path.display()));
    remote.git("checkout --quiet -b other");
    let hook = remote.path.join(".git/hooks/pre-receive");
    program(&hook, &format!("#!/bin/sh\n{touch}\n"));
    root.git(&format!("remote add origin {}", remote.path.display()));
    root.write(&[("main.tex", "changed\n")]);
    commit_all(&rig, "Second");
    rig.call("GitPush", json!({}));
    assert!(!marker.exists(), "the hook ran");
    assert_eq!(remote.git("cat-file blob main:main.tex"), "changed\n");

    // A push into the branch that is checked out there would write its files through its filters.
    remote.git("checkout --quiet main");
    remote.set("receive.denyCurrentBranch", "updateInstead");
    remote.set("filter.mine.smudge", &format!("{touch}; cat"));
    root.write(&[
        (".gitattributes", "* filter=mine\n"),
        ("main.tex", "again\n"),
    ]);
    commit_all(&rig, "Third");
    let refused = rig.refusal("GitPush", json!({}));
    assert!(!marker.exists(), "the filter ran");
    let said = refused.text();
    assert!(said.contains("branch is currently checked out"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_config_is_refused_before_using_the_repository() {
    let rig = open(&[("main.tex", MAIN)]);
    rig.call("GitInit", json!({}));
    let config = format!("[notes]\n  text = {}\n", "a".repeat(1_000_000));
    root(&rig).write(&[(".git/config", &config)]);
    assert_eq!(rig.refusal("GitStatus", json!({})).id(), "too_large");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repositorys_own_settings_for_how_git_connects_are_refused_until_taken_out() {
    let rig = repository(&[("main.tex", MAIN)]);
    let root = root(&rig);
    for (key, value) in [
        ("http.proxy", "http://proxy.invalid:8080"),
        ("http.sslVerify", "false"),
        ("remote.origin.proxy", "http://proxy.invalid:8080"),
        ("protocol.ext.allow", "always"),
    ] {
        root.set(key, value);
        let refused = rig.refusal("GitStatus", json!({}));
        let expected = (ErrorKind::Denied, "git_changes_connection");
        assert_eq!(refused.kind_and_id(), expected, "{key}");
        root.git(&format!("config --unset {key}"));
    }
    root.set("http.postBuffer", "1m");
    assert_eq!(status(&rig)["files"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_uses_git_only_on_files_within_its_reach() {
    let secret = (".env", "SECRET\n");
    let rig = open(&[("main.tex", MAIN), ("parts/a.tex", "A.\n"), secret]);
    rig.call("GitInit", json!({}));
    for (path, message) in [
        (".env", "not_writable"),
        (".git/config", "not_writable"),
        ("parts", "git_names_files"),
    ] {
        let paths = json!({ "paths": ["main.tex", path] });
        for (command, args) in [
            ("GitDiff", json!({ "path": path, "staged": false })),
            ("GitStage", paths.clone()),
            ("GitUnstage", paths.clone()),
            ("GitDiscard", paths),
        ] {
            let refused = rig.agent().refusal(command, args);
            assert_eq!(refused.id(), message, "{command} {path}");
        }
    }
    let both = json!({ "paths": ["main.tex", "parts/a.tex"] });
    let state = rig.agent().call("GitStage", both);
    let expected = [
        "main.tex added -",
        "parts/a.tex added -",
        ".env - untracked",
    ];
    assert_eq!(files(&state), expected);
}
