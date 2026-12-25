mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use common::{Library, Refused, Rig, SESSION};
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

async fn open(files: &[(&str, &str)]) -> Rig {
    Rig::open_with(files, |library| configure(library, false)).await
}

/// Runs git as a test sets things up, in `dir` and with the test's config only.
fn git(library: &Library, dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let out = (command.env("GIT_CONFIG_GLOBAL", library.path("gitconfig")))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args([
            "-c",
            "user.name=Other",
            "-c",
            "user.email=other@example.com",
            "-C",
        ])
        .arg(dir)
        .args(args)
        .output()
        .expect("git is installed");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {said}");
    String::from_utf8(out.stdout).unwrap()
}

/// Each file as "path staged unstaged", with "path ← from" for a rename.
fn files(state: &Value) -> Vec<String> {
    let files = state["files"].as_array().unwrap().iter();
    let change = |change: &Value| change.as_str().unwrap_or("-").to_owned();
    let file = |file: &Value| {
        let path = match file["from"].as_str() {
            Some(from) => format!("{} ← {from}", file["path"].as_str().unwrap()),
            None => file["path"].as_str().unwrap().to_owned(),
        };
        format!(
            "{path} {} {}",
            change(&file["staged"]),
            change(&file["unstaged"])
        )
    };
    files.map(file).collect()
}

fn refused(rig: &Rig, command: &str, args: Value) -> Refused {
    rig.reply(rig.send(SESSION, command, args)).unwrap_err()
}

fn commit_all(rig: &Rig, message: &str) -> Value {
    rig.call(
        "GitStage",
        json!({ "paths": files_at(&rig.call("GitStatus", json!({}))) }),
    );
    rig.call("GitCommit", json!({ "message": message }))
}

fn files_at(state: &Value) -> Vec<String> {
    let files = state["files"].as_array().unwrap().iter();
    files
        .map(|file| file["path"].as_str().unwrap().to_owned())
        .collect()
}

/// A bare repository beside the project, which it pushes to as `origin`.
fn remote(rig: &Rig) -> String {
    let remote = rig.library.path("remote.git");
    git(
        &rig.library,
        rig.library.dir.path(),
        &["init", "--quiet", "--bare", remote.to_str().unwrap()],
    );
    git(
        &rig.library,
        &rig.root(),
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    remote.to_string_lossy().into_owned()
}

/// Another clone of the remote, which commits `text` as `main.tex` and pushes it.
fn pushed_elsewhere(rig: &Rig, remote: &str, text: &str) {
    let other = rig.library.path("other");
    if !other.exists() {
        git(
            &rig.library,
            rig.library.dir.path(),
            &["clone", "--quiet", remote, "other"],
        );
    }
    git(&rig.library, &other, &["pull", "--quiet", "--no-rebase"]);
    fs::write(other.join("main.tex"), text).unwrap();
    git(
        &rig.library,
        &other,
        &["commit", "--quiet", "-am", "Theirs"],
    );
    git(&rig.library, &other, &["push", "--quiet"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_repository_lists_the_projects_files_and_keeps_texlocals_own_out() {
    let rig = open(&[("main.tex", MAIN), ("build/main.pdf", "pdf")]).await;
    assert_eq!(rig.call("GitStatus", json!({}))["repository"], false);
    let state = rig.call("GitInit", json!({}));
    assert_eq!(
        (&state["repository"], &state["branch"]),
        (&json!(true), &json!("main"))
    );
    assert_eq!(files(&state), ["main.tex - untracked"]);
    assert!(
        rig.root().join(".texlocal-history").is_dir()
            && rig.root().join(".texlocal.json").is_file()
    );
    // Git itself leaves them out too, and no file of the project changed.
    let status = git(
        &rig.library,
        &rig.root(),
        &["status", "--porcelain", "--untracked-files=all"],
    );
    assert_eq!(status, "?? main.tex\n");
    rig.call("GitStatus", json!({}));
    assert_eq!(rig.read(".git/info/exclude").matches("/build/").count(), 1);
    let refused = refused(&rig, "GitCommit", json!({ "message": "First" }));
    assert_eq!(refused.message["id"], "nothing_staged");
    let empty = refused_message(&rig, "GitCommit", json!({ "message": "  " }));
    assert_eq!(empty, "commit_needs_message");
    let id = commit_all(&rig, "First");
    assert_eq!(
        id,
        git(&rig.library, &rig.root(), &["rev-parse", "--short", "HEAD"]).trim()
    );
    assert_eq!(rig.call("GitStatus", json!({}))["files"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_inside_a_larger_repository_lists_and_commits_only_its_own_files() {
    let rig = open(&[("main.tex", MAIN)]).await;
    let (root, top) = (rig.root(), rig.root().parent().unwrap().to_owned());
    git(&rig.library, &top, &["init", "--quiet"]);
    fs::write(top.join("beside.tex"), "b\n").unwrap();
    let state = rig.call("GitStatus", json!({}));
    assert_eq!(state["inside"], top.to_str().unwrap());
    assert_eq!(files(&state), ["main.tex - untracked"]);
    let folder = root.file_name().unwrap().to_str().unwrap();
    let exclude = fs::read_to_string(top.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains(&format!("/{folder}/.texlocal.json\n")));
    commit_all(&rig, "First");
    let committed = git(&rig.library, &top, &["ls-files"]);
    assert_eq!(committed, format!("{folder}/main.tex\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_inside_a_larger_repository_takes_what_the_project_has_staged_and_leaves_the_rest_staged()
 {
    let rig = open(&[("main.tex", MAIN), ("old.tex", "old\n")]).await;
    let (root, top) = (rig.root(), rig.root().parent().unwrap().to_owned());
    let folder = root.file_name().unwrap().to_str().unwrap().to_owned();
    let run = |args: &[&str]| git(&rig.library, &top, args);
    let changed = || {
        let changed = run(&["status", "--porcelain", "--untracked-files=no"]);
        let mut changed: Vec<String> = changed.lines().map(str::to_owned).collect();
        changed.sort();
        changed
    };
    run(&["init", "--quiet"]);
    fs::write(top.join("beside.tex"), "b\n").unwrap();
    run(&["add", "--", "beside.tex"]);

    assert_eq!(
        refused_message(&rig, "GitCommit", json!({ "message": "None" })),
        "nothing_staged"
    );
    rig.call("GitStage", json!({ "paths": ["main.tex", "old.tex"] }));
    let first = rig.call("GitCommit", json!({ "message": "First" }));
    assert_eq!(first, run(&["rev-parse", "--short", "HEAD"]).trim());
    assert_eq!(
        run(&["ls-tree", "-r", "--name-only", "HEAD"]),
        format!("{folder}/main.tex\n{folder}/old.tex\n")
    );
    assert_eq!(changed(), ["A  beside.tex"]);
    run(&["commit", "--quiet", "--message", "Beside"]);

    let (marker, signer) = (rig.library.path("marker"), rig.library.path("signer"));
    for hook in ["post-commit", "reference-transaction", "post-index-change"] {
        let hook = top.join(".git/hooks").join(hook);
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    // The person's own setting to sign commits, with a program of theirs that signs.
    let signs = "#!/bin/sh\ncat > /dev/null\necho '[GNUPG:] SIG_CREATED ' >&2\necho SIGNED\n";
    fs::write(&signer, signs).unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o755)).unwrap();
    let config = rig.library.path("gitconfig");
    let signing = format!(
        "[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = {}\n",
        signer.display()
    );
    let own = fs::read_to_string(&config).unwrap();
    fs::write(&config, own + &signing).unwrap();

    fs::write(top.join("beside.tex"), "b\nmore\n").unwrap();
    fs::write(top.join("other.txt"), "o\n").unwrap();
    run(&["add", "--", "beside.tex", "other.txt"]);
    fs::write(root.join("main.tex"), "staged\n").unwrap();
    fs::write(root.join("new.tex"), "new\n").unwrap();
    fs::remove_file(root.join("old.tex")).unwrap();
    rig.call(
        "GitStage",
        json!({ "paths": ["main.tex", "new.tex", "old.tex"] }),
    );
    fs::write(root.join("main.tex"), "staged\nand since\n").unwrap();
    let before = run(&["rev-parse", "HEAD"]);
    // The test's own git runs the hooks.
    let _ = fs::remove_file(&marker);
    let second = rig.call("GitCommit", json!({ "message": "Second\n\nWith more." }));
    assert!(!marker.exists(), "no hook ran");

    assert_eq!(second, run(&["rev-parse", "--short", "HEAD"]).trim());
    assert_eq!(run(&["rev-parse", "HEAD~1"]), before);
    assert_eq!(
        run(&["diff-tree", "--name-status", "-r", "HEAD~1", "HEAD"]),
        format!("M\t{folder}/main.tex\nA\t{folder}/new.tex\nD\t{folder}/old.tex\n")
    );
    let main = format!("HEAD:{folder}/main.tex");
    assert_eq!(run(&["cat-file", "blob", &main]), "staged\n");
    let unstaged = format!(" M {folder}/main.tex");
    assert_eq!(changed(), [&unstaged, "A  other.txt", "M  beside.tex"]);
    assert_eq!(
        files(&rig.call("GitStatus", json!({}))),
        ["main.tex - modified"]
    );
    let commit = run(&["cat-file", "commit", "HEAD"]);
    assert!(commit.ends_with("\n\nSecond\n\nWith more.\n"), "{commit}");
    assert!(commit.contains("\ngpgsig SIGNED\n"), "{commit}");
    assert!(commit.contains("\nauthor Tester <tester@example.com> "));
    let log = run(&["reflog", "--format=%gs", "-1"]);
    assert_eq!(log, "commit: Second\n");
    let left: Vec<_> = fs::read_dir(top.join(".git"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(".texlocal-"))
        .collect();
    assert_eq!(left, [""; 0]);

    let (main, new) = (format!("{folder}/main.tex"), format!("{folder}/new.tex"));
    run(&["rm", "--cached", "--quiet", "--", &main, &new]);
    rig.call("GitCommit", json!({ "message": "Third" }));
    assert_eq!(
        run(&["ls-tree", "-r", "--name-only", "HEAD"]),
        "beside.tex\n"
    );
    assert_eq!(changed(), ["A  other.txt", "M  beside.tex"]);
}

fn refused_message(rig: &Rig, command: &str, args: Value) -> Value {
    refused(rig, command, args).message["id"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_change_is_listed_staged_and_not() {
    let files_now = [
        ("main.tex", MAIN),
        ("a.tex", "a\n"),
        ("gone.tex", "g\n"),
        ("old.tex", "o\n"),
    ];
    let rig = open(&files_now).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let root = rig.root();
    fs::write(root.join("main.tex"), "changed\n").unwrap();
    fs::write(root.join("a.tex"), "staged\n").unwrap();
    fs::remove_file(root.join("gone.tex")).unwrap();
    fs::write(root.join("added.tex"), "new\n").unwrap();
    fs::write(root.join("extra.tex"), "untracked\n").unwrap();
    git(&rig.library, &root, &["mv", "old.tex", "new.tex"]);
    rig.call("GitStage", json!({ "paths": ["a.tex", "added.tex"] }));
    let state = rig.call("GitStatus", json!({}));
    let mut listed = files(&state);
    listed.sort();
    assert_eq!(
        listed,
        [
            "a.tex modified -",
            "added.tex added -",
            "extra.tex - untracked",
            "gone.tex - deleted",
            "main.tex - modified",
            "new.tex ← old.tex renamed -",
        ]
    );
    let state = rig.call("GitUnstage", json!({ "paths": ["a.tex"] }));
    assert!(files(&state).contains(&"a.tex - modified".to_owned()));
    // Both sides of the rename come out, so a commit can't take the deletion alone.
    let state = rig.call("GitUnstage", json!({ "paths": ["new.tex"] }));
    let listed = files(&state);
    assert!(
        listed.contains(&"old.tex - deleted".to_owned()),
        "{listed:?}"
    );
    assert!(
        listed.contains(&"new.tex - untracked".to_owned()),
        "{listed:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_every_listed_file_passes_over_a_deletion_staged_already() {
    let rig = open(&[("main.tex", MAIN), ("gone.tex", "g\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    git(&rig.library, &rig.root(), &["rm", "--quiet", "gone.tex"]);
    fs::write(rig.root().join("main.tex"), "changed\n").unwrap();
    let both = json!({ "paths": ["gone.tex", "main.tex"] });
    let state = rig.call("GitStage", both.clone());
    assert_eq!(files(&state), ["gone.tex deleted -", "main.tex modified -"]);
    assert_eq!(files(&rig.call("GitStage", both)), files(&state));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_diff_compares_the_commit_with_the_index_or_the_index_with_the_saved_file() {
    let rig = open(&[("main.tex", "a\nb\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    // Unsaved edits are saved first, to stage and to compare.
    let doc = rig.open_document("main.tex");
    doc.edit(2, 1, "B", None, false);
    rig.call("GitStage", json!({ "paths": ["main.tex"] }));
    doc.edit(4, 0, "c\n", None, false);
    let diff = |staged: bool| rig.call("GitDiff", json!({ "path": "main.tex", "staged": staged }));
    let line = |kind: &str, text: &str| json!({ "type": kind, "value": text });
    let staged = [line("same", "a"), line("removed", "b"), line("added", "B")];
    assert_eq!(diff(true), json!(staged));
    let unstaged = [line("same", "a"), line("same", "B"), line("added", "c")];
    assert_eq!(diff(false), json!(unstaged));
    fs::write(rig.root().join("plot.png"), b"\x89PNG\0\0").unwrap();
    let binary = refused_message(
        &rig,
        "GitDiff",
        json!({ "path": "plot.png", "staged": false }),
    );
    assert_eq!(binary, "not_text");
}

#[tokio::test(flavor = "multi_thread")]
async fn stage_and_unstage_only_touch_the_files_chosen_even_for_pattern_names() {
    let rig = open(&[("main.tex", MAIN), ("*.tex", "one\n")]).await;
    rig.call("GitInit", json!({}));
    let paths = json!({ "paths": ["*.tex"] });
    let state = rig.call("GitStage", paths.clone());
    assert_eq!(files(&state), ["*.tex added -", "main.tex - untracked"]);
    rig.call("GitStage", json!({ "paths": ["main.tex"] }));
    let state = rig.call("GitUnstage", paths);
    assert_eq!(files(&state), ["main.tex added -", "*.tex - untracked"]);
    let unchanged = rig.call("GitUnstage", json!({ "paths": [] }));
    assert_eq!(files(&unchanged), files(&state));
}

#[tokio::test(flavor = "multi_thread")]
async fn discarding_a_staged_deletion_keeps_the_restored_file_when_its_name_has_been_reused() {
    let rig = open(&[("main.tex", MAIN), ("ch.tex", "first\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let root = rig.root();
    git(&rig.library, &root, &["rm", "--cached", "ch.tex"]);
    fs::write(root.join("ch.tex"), "another\n").unwrap();
    let discarded = rig.call("GitDiscard", json!({ "paths": ["ch.tex"] }));
    assert_eq!(files(&discarded), Vec::<String>::new());
    assert_eq!(rig.read("ch.tex"), "first\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn discarding_a_new_file_that_was_already_removed_just_unstages_it() {
    let rig = open(&[("main.tex", MAIN), ("ch.tex", "first\n")]).await;
    rig.call("GitInit", json!({}));
    let paths = json!({ "paths": ["ch.tex"] });
    rig.call("GitStage", paths.clone());
    fs::remove_file(rig.root().join("ch.tex")).unwrap();
    let discarded = rig.call("GitDiscard", paths);
    assert_eq!(files(&discarded), ["main.tex - untracked"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_in_conflict_compares_with_this_side_of_the_merge_and_is_discarded_to_it() {
    let rig = open(&[("main.tex", "one\n"), ("gone.tex", "one\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let root = rig.root();
    let run = |args: &[&str]| git(&rig.library, &root, args);
    run(&["checkout", "--quiet", "-b", "theirs"]);
    fs::write(root.join("main.tex"), "theirs\n").unwrap();
    fs::write(root.join("gone.tex"), "theirs\n").unwrap();
    run(&["commit", "--quiet", "-am", "Theirs"]);
    run(&["checkout", "--quiet", "main"]);
    fs::write(root.join("main.tex"), "ours\n").unwrap();
    run(&["rm", "--quiet", "gone.tex"]);
    run(&["commit", "--quiet", "-am", "Ours"]);
    run(&["branch", "--quiet", "--set-upstream-to", "theirs"]);
    rig.call("GitPull", json!({}));
    // Tracked without its content staged, which Git calls an intent to add.
    fs::write(root.join("new.tex"), "new\n").unwrap();
    run(&["add", "--intent-to-add", "new.tex"]);
    let mut listed = files(&rig.call("GitStatus", json!({})));
    listed.sort();
    assert_eq!(
        listed,
        [
            "gone.tex - conflicted",
            "main.tex - conflicted",
            "new.tex - added"
        ]
    );

    let diff = |staged: bool| rig.call("GitDiff", json!({ "path": "main.tex", "staged": staged }));
    let same = json!({ "type": "same", "value": "ours" });
    assert!(diff(false).as_array().unwrap().contains(&same));
    assert_eq!(diff(true), json!([]));

    let paths = json!({ "paths": ["main.tex", "gone.tex", "new.tex"] });
    let state = rig.call("GitDiscard", paths);
    assert_eq!(files(&state), [""; 0]);
    assert_eq!(rig.read("main.tex"), "ours\n");
    assert!(!root.join("gone.tex").exists() && !root.join("new.tex").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn discarded_changes_can_be_put_back_from_history() {
    let rig = open(&[("main.tex", MAIN), ("ch.tex", "theirs\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    fs::write(rig.root().join("ch.tex"), "mine\n").unwrap();
    rig.call("GitStage", json!({ "paths": ["ch.tex"] }));
    let state = rig.call("GitDiscard", json!({ "paths": ["ch.tex"] }));
    assert_eq!(state["files"], json!([]));
    assert_eq!(rig.read("ch.tex"), "theirs\n");
    let versions = rig.call("ListVersions", json!({}));
    let versions = versions.as_array().unwrap();
    let before = versions
        .iter()
        .find(|version| version["reason"] == "discard")
        .unwrap();
    assert_eq!(before["reasonTitle"], "Before Discarding Changes");
    rig.call(
        "RestoreVersion",
        json!({ "id": before["id"], "paths": ["ch.tex"] }),
    );
    assert_eq!(rig.read("ch.tex"), "mine\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_without_an_identity_says_how_to_give_one() {
    let rig = Rig::open_with(&[("main.tex", MAIN)], |library| configure(library, true)).await;
    rig.call("GitInit", json!({}));
    rig.call("GitStage", json!({ "paths": ["main.tex"] }));
    let refused = refused(&rig, "GitCommit", json!({ "message": "First" }));
    assert_eq!(
        (refused.kind, &refused.message["id"]),
        (ErrorKind::Invalid, &json!("git_no_identity"))
    );
    assert!(
        refused.message["text"]
            .as_str()
            .unwrap()
            .contains("git config --global user.name")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_reaches_the_open_document_and_a_conflict_is_left_to_resolve_or_abort() {
    let rig = open(&[("main.tex", "one\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let remote = remote(&rig);
    rig.call("GitPush", json!({}));
    assert_eq!(rig.call("GitStatus", json!({}))["upstream"], "origin/main");
    pushed_elsewhere(&rig, &remote, "two\n");
    let doc = rig.open_document("main.tex");
    let state = rig.call("GitPull", json!({}));
    assert_eq!((&state["files"], &state["behind"]), (&json!([]), &json!(0)));
    let reload = rig.event("reload", |reload| reload["path"] == "main.tex");
    common::apply(&doc, &reload["edits"][0]);
    assert_eq!(doc.with(|source| source.text()), "two\n");
    let versions = rig.call("ListVersions", json!({}));
    assert!(
        versions
            .as_array()
            .unwrap()
            .iter()
            .any(|version| version["reasonTitle"] == "Before a Pull")
    );

    pushed_elsewhere(&rig, &remote, "theirs\n");
    fs::write(rig.root().join("main.tex"), "ours\n").unwrap();
    commit_all(&rig, "Ours");
    let rejected = refused_message(&rig, "GitPush", json!({}));
    assert_eq!(rejected, "push_rejected");
    let state = rig.call("GitPull", json!({}));
    assert_eq!(state["merging"], true);
    assert_eq!(files(&state), ["main.tex - conflicted"]);
    assert!(rig.read("main.tex").contains("<<<<<<<"));
    let conflicted = rig.read("main.tex");
    pushed_elsewhere(&rig, &remote, "theirs again\n");
    let again = refused(&rig, "GitPull", json!({}));
    assert_eq!(
        (again.kind, &again.message["id"]),
        (ErrorKind::Conflict, &json!("conflicts_left"))
    );
    assert_eq!(rig.read("main.tex"), conflicted);
    let state = rig.call("GitStatus", json!({}));
    assert_eq!(
        (&state["merging"], files(&state)),
        (&json!(true), vec!["main.tex - conflicted".to_owned()])
    );
    let state = rig.call("GitAbortMerge", json!({}));
    assert_eq!(
        (&state["merging"], &state["files"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(rig.read("main.tex"), "ours\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_stopped_by_a_conflict_beside_the_project_names_the_file() {
    let rig = open(&[("main.tex", MAIN)]).await;
    let top = rig.root().parent().unwrap().to_owned();
    let run = |dir: &Path, args: &[&str]| git(&rig.library, dir, args);
    run(&top, &["init", "--quiet"]);
    fs::write(top.join("beside.tex"), "one\n").unwrap();
    run(&top, &["add", "beside.tex"]);
    run(&top, &["commit", "--quiet", "-m", "First"]);
    let there = rig.library.path("there");
    run(&top, &["clone", "--quiet", ".", there.to_str().unwrap()]);
    for (dir, text) in [(&there, "theirs\n"), (&top, "ours\n")] {
        fs::write(dir.join("beside.tex"), text).unwrap();
        run(dir, &["commit", "--quiet", "-am", text]);
    }
    run(&top, &["remote", "add", "origin", there.to_str().unwrap()]);
    run(&top, &["fetch", "--quiet", "origin"]);
    run(
        &top,
        &["branch", "--quiet", "--set-upstream-to", "origin/main"],
    );
    let stopped = refused(&rig, "GitPull", json!({}));
    let said = stopped.message["text"].as_str().unwrap();
    assert!(said.contains("Merge conflict in beside.tex"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clone_from_a_url_is_a_new_project_and_a_failed_one_leaves_nothing() {
    let library = Library::new();
    configure(&library, false);
    let source = library.path("source");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("paper.tex"), MAIN).unwrap();
    git(&library, &source, &["init", "--quiet"]);
    git(&library, &source, &["add", "paper.tex"]);
    git(&library, &source, &["commit", "--quiet", "-m", "Paper"]);
    git(
        &library,
        library.dir.path(),
        &["clone", "--quiet", "--bare", "source", "Paper.git"],
    );

    let url = library.path("Paper.git");
    let cloned = library
        .call("CloneProject", json!({ "url": url, "name": null }))
        .await;
    assert_eq!(
        (&cloned["name"], &cloned["mainFile"]),
        (&json!("Paper"), &json!("paper.tex"))
    );
    let root = library.project_root(cloned["id"].as_str().unwrap());
    assert_eq!(
        git(&library, &root, &["status", "--porcelain"]),
        "",
        "its settings are left out"
    );

    let data = || fs::read_dir(library.path("data")).unwrap().count();
    let before = data();
    let missing = json!({ "url": library.path("Missing.git"), "name": "Missing" });
    assert_eq!(
        library.refuse("CloneProject", missing).await,
        ErrorKind::Internal
    );
    let option = json!({ "url": "--upload-pack=touch marker", "name": null });
    assert_eq!(
        library.refuse("CloneProject", option).await,
        ErrorKind::Invalid
    );
    assert_eq!(data(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repositorys_own_hooks_and_programs_dont_run() {
    let rig = open(&[("main.tex", MAIN)]).await;
    rig.call("GitInit", json!({}));
    let (root, marker) = (rig.root(), rig.library.path("marker"));
    let touch = format!("touch '{}'", marker.display());
    let set = |key: &str, value: &str| git(&rig.library, &root, &["config", key, value]);
    set("core.fsmonitor", &format!("{touch}; false"));
    let hook = root.join(".git/hooks/post-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{touch}\n")).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    commit_all(&rig, "First");
    assert!(!marker.exists(), "neither the monitor nor the hook ran");

    set("remote.origin.url", "ssh://example.invalid/paper.git");
    set("core.sshCommand", &touch);
    let refused = refused(&rig, "GitPull", json!({}));
    assert_eq!(
        (refused.kind, &refused.message["id"]),
        (ErrorKind::Denied, &json!("git_runs_a_program"))
    );
    git(
        &rig.library,
        &root,
        &["config", "--unset", "core.sshCommand"],
    );
    fs::write(root.join(".gitattributes"), "* filter=mine\n").unwrap();
    set("filter.mine.clean", &touch);
    assert_eq!(
        refused_message(&rig, "GitStage", json!({ "paths": ["main.tex"] })),
        "git_runs_a_program"
    );
    assert!(
        !marker.exists(),
        "neither the ssh command nor the filter ran"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_that_cant_be_written_to_still_gives_its_status() {
    let rig = open(&[("main.tex", MAIN)]).await;
    let root = rig.root();
    git(&rig.library, &root, &["init", "--quiet"]);
    let exclude = root.join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(&exclude, "").unwrap();
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o444)).unwrap();
    assert_eq!(rig.call("GitStatus", json!({}))["repository"], true);
    // Nor is a file elsewhere written to through a link.
    let elsewhere = rig.library.path("elsewhere");
    fs::write(&elsewhere, "kept").unwrap();
    fs::remove_file(&exclude).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &exclude).unwrap();
    assert_eq!(rig.call("GitStatus", json!({}))["repository"], true);
    assert_eq!(fs::read_to_string(elsewhere).unwrap(), "kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submodules_own_programs_dont_run() {
    let rig = open(&[("main.tex", MAIN)]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let (root, marker) = (rig.root(), rig.library.path("marker"));
    let (sub, source) = (root.join("sub"), rig.library.path("source"));
    let run = |dir: &Path, args: &[&str]| git(&rig.library, dir, args);
    fs::create_dir(&source).unwrap();
    run(&source, &["init", "--quiet"]);
    fs::write(source.join(".gitattributes"), "* filter=mine\n").unwrap();
    fs::write(source.join("a.txt"), "one\n").unwrap();
    run(&source, &["add", "."]);
    run(&source, &["commit", "--quiet", "--message", "Sub"]);
    let add = "-c protocol.file.allow=always submodule --quiet add ../../source sub";
    run(&root, &add.split(' ').collect::<Vec<_>>());
    run(
        &sub,
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "--message",
            "Unpushed",
        ],
    );
    run(&root, &["add", "sub"]);
    run(&root, &["commit", "--quiet", "--message", "With sub"]);
    remote(&rig);
    let touch = format!("touch '{}'; cat", marker.display());
    run(
        &sub,
        &["remote", "set-url", "origin", "ssh://example.invalid/sub"],
    );
    for key in ["filter.mine.clean", "filter.mine.smudge", "core.sshCommand"] {
        run(&sub, &["config", key, &touch]);
    }
    run(&root, &["config", "submodule.recurse", "true"]);
    run(&root, &["config", "push.recurseSubmodules", "on-demand"]);
    fs::write(sub.join("a.txt"), "two, longer\n").unwrap();
    rig.call("GitStatus", json!({}));
    assert!(!marker.exists(), "the submodule's filter ran");
    rig.call("GitPush", json!({}));
    assert!(!marker.exists(), "the submodule's ssh command ran");

    // A merge to abort, for which Git puts files back.
    let commit = |text: &str| {
        fs::write(root.join("main.tex"), text).unwrap();
        run(&root, &["commit", "--quiet", "--message", text, "main.tex"]);
    };
    let switch = |options: &[&str]| {
        run(
            &root,
            &[&["checkout", "--quiet", "--no-recurse-submodules"], options].concat(),
        );
    };
    switch(&["-b", "theirs"]);
    commit("theirs\n");
    switch(&["main"]);
    commit("ours\n");
    run(&root, &["branch", "--quiet", "--set-upstream-to", "theirs"]);
    let _ = fs::remove_file(&marker);
    rig.call("GitPull", json!({}));
    rig.call("GitAbortMerge", json!({}));
    assert!(!marker.exists(), "the submodule's filter ran in an abort");
    assert_eq!(
        fs::read_to_string(sub.join("a.txt")).unwrap(),
        "two, longer\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_to_a_folder_runs_no_program_of_the_repository_there() {
    let rig = open(&[("main.tex", MAIN)]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let (remote, marker) = (rig.library.path("remote"), rig.library.path("marker"));
    git(
        &rig.library,
        rig.library.dir.path(),
        &["clone", "--quiet", rig.root().to_str().unwrap(), "remote"],
    );
    let run = |args: &[&str]| git(&rig.library, &remote, args);
    run(&["checkout", "--quiet", "-b", "other"]);
    let touch = format!("touch '{}'", marker.display());
    let hook = remote.join(".git/hooks/pre-receive");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, format!("#!/bin/sh\n{touch}\n")).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &rig.library,
        &rig.root(),
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(rig.root().join("main.tex"), "changed\n").unwrap();
    commit_all(&rig, "Second");
    rig.call("GitPush", json!({}));
    assert!(!marker.exists(), "the hook ran");
    assert_eq!(run(&["cat-file", "blob", "main:main.tex"]), "changed\n");

    // A push into the branch that is checked out there would write its files through its filters.
    run(&["checkout", "--quiet", "main"]);
    run(&["config", "receive.denyCurrentBranch", "updateInstead"]);
    run(&["config", "filter.mine.smudge", &format!("{touch}; cat")]);
    fs::write(rig.root().join(".gitattributes"), "* filter=mine\n").unwrap();
    fs::write(rig.root().join("main.tex"), "again\n").unwrap();
    commit_all(&rig, "Third");
    let refused = refused(&rig, "GitPush", json!({}));
    assert!(!marker.exists(), "the filter ran");
    let said = refused.message["text"].as_str().unwrap();
    assert!(said.contains("branch is currently checked out"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_config_is_refused_before_using_the_repository() {
    let rig = open(&[("main.tex", MAIN)]).await;
    rig.call("GitInit", json!({}));
    let config = format!("[notes]\n  text = {}\n", "a".repeat(1_000_000));
    fs::write(rig.root().join(".git/config"), config).unwrap();
    assert_eq!(refused_message(&rig, "GitStatus", json!({})), "too_large");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repositorys_own_settings_for_how_git_connects_are_refused_until_taken_out() {
    let rig = open(&[("main.tex", MAIN)]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let root = rig.root();
    for (key, value) in [
        ("http.proxy", "http://proxy.invalid:8080"),
        ("http.sslVerify", "false"),
        ("remote.origin.proxy", "http://proxy.invalid:8080"),
        ("protocol.ext.allow", "always"),
    ] {
        git(&rig.library, &root, &["config", key, value]);
        let refused = refused(&rig, "GitStatus", json!({}));
        assert_eq!(
            (refused.kind, &refused.message["id"]),
            (ErrorKind::Denied, &json!("git_changes_connection")),
            "{key}"
        );
        git(&rig.library, &root, &["config", "--unset", key]);
    }
    git(&rig.library, &root, &["config", "http.postBuffer", "1m"]);
    assert_eq!(rig.call("GitStatus", json!({}))["files"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_uses_git_only_on_files_within_its_reach() {
    let rig = open(&[
        ("main.tex", MAIN),
        ("parts/a.tex", "A.\n"),
        (".env", "SECRET\n"),
    ])
    .await;
    rig.call("GitInit", json!({}));
    let ask = |command, args| rig.sessions.ask(SESSION, command, args);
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
            let refused = ask(command, args).await.unwrap_err();
            assert_eq!(refused.message.id, message, "{command} {path}");
        }
    }
    let state = ask("GitStage", json!({ "paths": ["main.tex", "parts/a.tex"] })).await;
    assert_eq!(
        files(&state.unwrap()),
        [
            "main.tex added -",
            "parts/a.tex added -",
            ".env - untracked"
        ]
    );
}
