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
    let edit = &reload["edits"][0];
    let at = |key: &str| edit[key].as_u64().unwrap() as u32;
    doc.edit(
        at("start"),
        at("length"),
        edit["text"].as_str().unwrap(),
        None,
        false,
    );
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
    let state = rig.call("GitAbortMerge", json!({}));
    assert_eq!(
        (&state["merging"], &state["files"]),
        (&json!(false), &json!([]))
    );
    assert_eq!(rig.read("main.tex"), "ours\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_is_refused_while_conflicts_are_left_from_before() {
    let rig = open(&[("main.tex", "one\n")]).await;
    rig.call("GitInit", json!({}));
    commit_all(&rig, "First");
    let remote = remote(&rig);
    rig.call("GitPush", json!({}));
    pushed_elsewhere(&rig, &remote, "theirs\n");
    fs::write(rig.root().join("main.tex"), "ours\n").unwrap();
    commit_all(&rig, "Ours");
    let state = rig.call("GitPull", json!({}));
    assert_eq!(files(&state), ["main.tex - conflicted"]);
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
async fn an_agent_has_its_own_git() {
    let rig = open(&[("main.tex", MAIN)]).await;
    let paths = json!({ "paths": ["main.tex"] });
    for (command, args) in [
        ("GitStatus", json!({})),
        ("GitDiff", json!({ "path": "main.tex", "staged": false })),
        ("GitStage", paths.clone()),
        ("GitUnstage", paths.clone()),
        ("GitDiscard", paths),
        ("GitCommit", json!({ "message": "Mine" })),
        ("GitInit", json!({})),
        ("GitPull", json!({})),
        ("GitPush", json!({})),
        ("GitAbortMerge", json!({})),
    ] {
        let refused = rig.sessions.ask(SESSION, command, args).await.unwrap_err();
        assert_eq!(refused.message.id, "git_not_for_agents", "{command}");
    }
    assert!(!rig.root().join(".git").exists());
}
