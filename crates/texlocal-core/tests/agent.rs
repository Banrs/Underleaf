mod common;

use std::time::Duration;

use common::{Rig, SESSION};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;

const MAIN: &str = "\\documentclass{article}
\\begin{document}
\\section{Intro}\\label{intro}
See \\ref{intro}, \\ref{nowhere} and \\cite{known}.
\\input{ch}
\\bibliography{refs}
\\end{document}
";
const CHAPTER: &str = "\\subsection{Chapter}\\label{ch}\nBack to \\ref{intro}.\n";
const REFS: &str = "@article{known, author={Ada Lovelace}, year={1843}, title={Notes}}\n";

async fn project() -> Rig {
    Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER), ("refs.bib", REFS)]).await
}

async fn ask(rig: &Rig, command: &str, args: Value) -> Value {
    let answer = rig.sessions.ask(SESSION, command, args).await;
    answer.unwrap_or_else(|err| panic!("{command}: {err:?}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_question_is_answered_to_it_and_not_to_the_apps_listener() {
    let rig = project().await;
    rig.forget();
    let summary = ask(&rig, "ProjectSummary", json!({})).await;
    assert_eq!(summary["name"], "P");
    assert_eq!(summary["settings"]["mainFile"], "main.tex");
    assert_eq!(summary["files"], json!(["ch.tex", "main.tex", "refs.bib"]));
    assert_eq!(summary["shown"]["path"], "main.tex");
    rig.listen(Duration::from_millis(200));
    assert!(!rig.heard("reply"), "{:?}", rig.said());

    let open = rig.sessions.open_projects();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].session, open[0].name.as_str()), (SESSION, "P"));
    assert_eq!(open[0].root, rig.root());

    let refused = rig.sessions.ask(SESSION, "CloseProject", json!({})).await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Invalid);
    let gone = rig
        .sessions
        .ask(SESSION + 1, "ProjectSummary", json!({}))
        .await;
    assert_eq!(gone.unwrap_err().kind, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_read_as_the_editor_has_it_with_its_unsaved_edits() {
    let rig = project().await;
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% unsaved\n", None, false);
    let read = ask(
        &rig,
        "ReadText",
        json!({ "path": "ch.tex", "from": 1, "to": 1 }),
    )
    .await;
    assert_eq!(read["text"], "% unsaved\n");
    assert_eq!(
        (read["lines"].clone(), read["unsaved"].clone()),
        (json!(3), json!(true))
    );
    let read = ask(&rig, "ReadText", json!({ "path": "refs.bib" })).await;
    assert_eq!(
        (read["text"].as_str(), read["unsaved"].clone()),
        (Some(REFS), json!(false))
    );
    let missing = rig
        .sessions
        .ask(SESSION, "ReadText", json!({ "path": "nope.tex" }))
        .await;
    assert_eq!(missing.unwrap_err().kind, ErrorKind::NotFound);
    let escaping = rig
        .sessions
        .ask(SESSION, "ReadText", json!({ "path": "../x.tex" }))
        .await;
    assert_eq!(escaping.unwrap_err().kind, ErrorKind::Invalid);
    let outside = rig.library.path("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    std::os::unix::fs::symlink(&outside, rig.root().join("link.txt")).unwrap();
    let linked = rig
        .sessions
        .ask(SESSION, "ReadText", json!({ "path": "link.txt" }))
        .await;
    assert_eq!(linked.unwrap_err().kind, ErrorKind::Invalid);
    std::fs::write(rig.root().join("figure.png"), [0x89, b'P', b'N', b'G']).unwrap();
    let binary = rig
        .sessions
        .ask(SESSION, "ReadText", json!({ "path": "figure.png" }))
        .await;
    assert_eq!(binary.unwrap_err().kind, ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_citations_headings_and_checks_come_from_the_projects_scan() {
    let rig = project().await;
    rig.section("outline", |outline| !outline.is_null());
    let labels = ask(&rig, "LabelIndex", json!({})).await;
    let names: Vec<&str> = labels
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["ch", "intro", "nowhere"]);
    let intro = ask(&rig, "LabelIndex", json!({ "name": "intro" })).await;
    assert_eq!(
        intro[0]["defined"],
        json!([{ "file": "main.tex", "line": 3 }])
    );
    assert_eq!(intro[0]["used"].as_array().unwrap().len(), 2);

    let known = ask(&rig, "CitationIndex", json!({ "key": "known" })).await;
    assert_eq!(
        known[0]["defined"],
        json!([{ "file": "refs.bib", "line": 1 }])
    );
    assert!(known[0]["detail"].as_str().unwrap().contains("Notes"));

    let headings = ask(&rig, "Headings", json!({})).await;
    let titles: Vec<(&str, &str, u64)> = (headings["headings"].as_array().unwrap().iter())
        .map(|h| {
            (
                h["title"].as_str().unwrap(),
                h["file"].as_str().unwrap(),
                h["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(titles, [("Intro", "main.tex", 3), ("Chapter", "ch.tex", 1)]);
    assert!(headings["words"].as_u64().unwrap() > 0);

    let issues = ask(&rig, "Issues", json!({})).await;
    let nowhere = (issues["issues"].as_array().unwrap().iter())
        .find(|issue| issue["message"].as_str().unwrap().contains("nowhere"))
        .unwrap();
    assert_eq!(nowhere["from"], "check");
    assert_eq!(
        (nowhere["file"].clone(), nowhere["line"].clone()),
        (json!("main.tex"), json!(4))
    );
    assert_eq!(issues["build"]["last"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_an_agent_asks_for_is_answered_when_it_ends_and_saves_the_edits_first() {
    let rig = project().await;
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% saved by the build\n", None, false);
    let built = ask(&rig, "BuildAndWait", json!({})).await;
    assert_eq!(built["build"]["compiling"], false);
    assert!(built["build"]["last"].is_object(), "{built}");
    assert!(rig.read("ch.tex").starts_with("% saved by the build\n"));
    let summary = ask(&rig, "ProjectSummary", json!({})).await;
    assert_eq!(summary["build"]["last"], built["build"]["last"]);
}

fn asking_about(program: &'static str) -> impl Fn(&Value) -> bool {
    move |e: &Value| {
        e["type"] == "library"
            && e["value"]["type"] == "agents"
            && (e["value"]["value"]["connected"].as_array().unwrap().iter())
                .any(|agent| agent["program"] == program && agent["asking"] == true)
    }
}

fn asking_id(event: &Value, program: &str) -> Value {
    let connected = event["value"]["value"]["connected"].as_array().unwrap();
    let agent = connected
        .iter()
        .find(|agent| agent["program"] == program && agent["asking"] == true);
    agent.unwrap()["id"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_asked_about_once_per_folder_and_a_lasting_answer_is_kept() {
    let rig = project().await;
    let service = &rig.library.service;
    let root = rig.root();
    let refused = service
        .connect_agent("claude")
        .allowed(SESSION, "P", &root)
        .await;
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Denied);

    rig.library
        .call("SetAgentAccess", json!({ "access": "whileOpen" }))
        .await;
    let agent = service.connect_agent("claude");
    let waiting = tokio::spawn({
        let root = root.clone();
        async move { agent.allowed(SESSION, "P", &root).await.map(|()| agent) }
    });
    let id = asking_id(&rig.find(asking_about("claude")), "claude");
    rig.library
        .call("AnswerAgent", json!({ "id": id, "answer": "alwaysAllow" }))
        .await;
    let agent = waiting.await.unwrap().unwrap();
    agent.allowed(SESSION, "P", &root.join("ch")).await.unwrap();
    service
        .connect_agent("claude")
        .allowed(SESSION, "P", &root)
        .await
        .unwrap();

    let other = service.connect_agent("codex");
    let stopped = tokio::spawn({
        let root = root.clone();
        async move { other.allowed(SESSION, "P", &root).await }
    });
    rig.find(asking_about("codex"));
    rig.library
        .call("SetAgentAccess", json!({ "access": "never" }))
        .await;
    assert_eq!(stopped.await.unwrap().unwrap_err().kind, ErrorKind::Denied);
    let later = agent.allowed(SESSION, "P", &root).await;
    assert_eq!(later.unwrap_err().kind, ErrorKind::Denied);

    let settings = std::fs::read_to_string(rig.library.path("state/.texlocal-app.json")).unwrap();
    let settings: Value = serde_json::from_str(&settings).unwrap();
    assert_eq!(
        settings.get("agentAccess"),
        None,
        "never is the default, so it isn't kept"
    );
    assert_eq!(
        settings["agentGrants"],
        json!([{ "program": "claude", "folder": root, "until": null }])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_a_day_lets_the_program_in_and_dont_allow_keeps_nothing() {
    let rig = project().await;
    let service = &rig.library.service;
    let root = rig.root();
    rig.library
        .call("SetAgentAccess", json!({ "access": "always" }))
        .await;
    for (program, answer) in [("codex", "dontAllow"), ("claude", "allowForADay")] {
        let agent = service.connect_agent(program);
        let waiting = tokio::spawn({
            let root = root.clone();
            async move { agent.allowed(SESSION, "P", &root).await }
        });
        let id = asking_id(&rig.find(asking_about(program)), program);
        rig.library
            .call("AnswerAgent", json!({ "id": id, "answer": answer }))
            .await;
        assert_eq!(waiting.await.unwrap().is_ok(), answer != "dontAllow");
    }
    let unknown = rig
        .library
        .refuse("AnswerAgent", json!({ "id": 999, "answer": "dontAllow" }))
        .await;
    assert_eq!(unknown, ErrorKind::NotFound);
    let settings = std::fs::read_to_string(rig.library.path("state/.texlocal-app.json")).unwrap();
    let grants = serde_json::from_str::<Value>(&settings).unwrap()["agentGrants"].clone();
    assert_eq!(grants.as_array().unwrap().len(), 1);
    assert_eq!(grants[0]["program"], "claude");
    assert!(grants[0]["until"].as_u64().is_some());
    rig.library.call("ForgetAgentGrants", json!({})).await;
    let settings = std::fs::read_to_string(rig.library.path("state/.texlocal-app.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&settings).unwrap()["agentGrants"],
        Value::Null
    );
}

fn asking_at(folder: &std::path::Path) -> impl Fn(&Value) -> bool {
    let folder = folder.to_string_lossy().into_owned();
    move |e: &Value| {
        e["type"] == "library"
            && e["value"]["type"] == "agents"
            && (e["value"]["value"]["connected"].as_array().unwrap().iter())
                .any(|agent| agent["asking"] == true && agent["folder"] == folder.as_str())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_is_asked_about_one_folder_at_a_time_and_an_answer_is_for_the_one_shown() {
    let rig = project().await;
    let service = &rig.library.service;
    rig.library
        .call("SetAgentAccess", json!({ "access": "whileOpen" }))
        .await;
    let agent = std::sync::Arc::new(service.connect_agent("claude"));
    let (shown, other) = (rig.root(), rig.library.path("secret"));
    let ask = |folder: std::path::PathBuf| {
        let agent = std::sync::Arc::clone(&agent);
        tokio::spawn(async move { agent.allowed(SESSION, "P", &folder).await })
    };
    let first = ask(shown.clone());
    let asked = rig.find(asking_at(&shown));
    let second = ask(other.clone());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let id = asking_id(&asked, "claude");
    rig.library
        .call("AnswerAgent", json!({ "id": id, "answer": "alwaysAllow" }))
        .await;
    first.await.unwrap().unwrap();
    let asked = rig.find(asking_at(&other));
    rig.library
        .call(
            "AnswerAgent",
            json!({ "id": asking_id(&asked, "claude"), "answer": "dontAllow" }),
        )
        .await;
    assert_eq!(second.await.unwrap().unwrap_err().kind, ErrorKind::Denied);

    let settings = std::fs::read_to_string(rig.library.path("state/.texlocal-app.json")).unwrap();
    let grants = serde_json::from_str::<Value>(&settings).unwrap()["agentGrants"].clone();
    assert_eq!(
        grants,
        json!([{ "program": "claude", "folder": shown, "until": null }])
    );
    assert_eq!(asked["value"]["value"]["connected"][0]["session"], SESSION);
}

fn reasons(rig: &Rig) -> Vec<Value> {
    let versions = rig.call("ListVersions", json!({}));
    let versions = versions.as_array().unwrap().iter();
    versions.map(|version| version["reason"].clone()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_writes_and_edits_files_with_a_version_before_its_first_edit() {
    let rig = project().await;
    let written = ask(
        &rig,
        "WriteText",
        json!({ "path": "notes/todo.tex", "text": "first\nsecond\n" }),
    )
    .await;
    assert_eq!(
        written["written"],
        json!([{ "file": "notes/todo.tex", "count": 0 }])
    );
    assert!(written["snapshot"].is_string(), "{written}");
    assert_eq!(rig.read("notes/todo.tex"), "first\nsecond\n");
    rig.section("tree", |tree| tree.to_string().contains("todo.tex"));
    let edit = |old: &str, new: &str, all| json!({ "path": "notes/todo.tex", "old": old, "new": new, "all": all });
    let edited = ask(&rig, "EditText", edit("second", "2nd", false)).await;
    assert!(
        edited["snapshot"].is_null(),
        "one version for a burst: {edited}"
    );
    assert_eq!(rig.read("notes/todo.tex"), "first\n2nd\n");
    let refused = |args| rig.sessions.ask(SESSION, "EditText", args);
    assert_eq!(
        refused(edit("absent", "x", false)).await.unwrap_err().kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        refused(edit("\n", "x", false)).await.unwrap_err().kind,
        ErrorKind::Conflict
    );
    ask(&rig, "EditText", edit("\n", " \n", true)).await;
    assert_eq!(rig.read("notes/todo.tex"), "first \n2nd \n");
    assert_eq!(reasons(&rig).iter().filter(|r| *r == "agent").count(), 1);

    let refused = |path: &str| {
        let args = json!({ "path": path, "text": "x" });
        rig.sessions.ask(SESSION, "WriteText", args)
    };
    for path in ["build/x.tex", ".texlocal.json", "../out.tex", "figure.png"] {
        assert_eq!(
            refused(path).await.unwrap_err().kind,
            ErrorKind::Invalid,
            "{path}"
        );
    }
    let outside = rig.library.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, rig.root().join("linked")).unwrap();
    assert_eq!(
        refused("linked/x.tex").await.unwrap_err().kind,
        ErrorKind::Invalid
    );
    assert!(!outside.join("x.tex").exists());
    // The agent's own writes aren't changes from outside.
    std::thread::sleep(Duration::from_secs(4));
    assert!(
        !reasons(&rig).contains(&json!("outside")),
        "{:?}",
        reasons(&rig)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_edit_of_the_shown_document_reaches_the_editor_as_an_undoable_reload() {
    let rig = project().await;
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "% typed\n", None, false);
    let args = json!({ "path": "main.tex", "old": "Intro", "new": "Introduction", "all": false });
    ask(&rig, "EditText", args).await;
    assert!(rig.read("main.tex").starts_with("% typed\n"), "saved first");
    assert!(rig.read("main.tex").contains("\\section{Introduction}"));
    // The app applies it as an edit, which the session takes as the disk's text.
    let reload = rig.event("reload", |edits| edits["path"] == "main.tex");
    let edit = &reload["edits"][0];
    let at = |key: &str| edit[key].as_u64().unwrap() as u32;
    doc.edit(
        at("start"),
        at("length"),
        edit["text"].as_str().unwrap(),
        None,
        false,
    );
    assert!(
        doc.with(|source| source.text())
            .contains("\\section{Introduction}")
    );

    let renamed = ask(
        &rig,
        "AgentRename",
        json!({ "kind": "label", "from": "intro", "to": "start" }),
    )
    .await;
    let files: Vec<&str> = (renamed["written"].as_array().unwrap().iter())
        .map(|w| w["file"].as_str().unwrap())
        .collect();
    assert!(
        files.contains(&"ch.tex") && files.contains(&"main.tex"),
        "{renamed}"
    );
    assert!(rig.read("ch.tex").contains("\\ref{start}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_edit_before_the_editor_takes_the_first_keeps_both() {
    let rig = project().await;
    let _doc = rig.open_document("main.tex");
    let edit =
        |old: &str, new: &str| json!({ "path": "main.tex", "old": old, "new": new, "all": false });
    ask(&rig, "EditText", edit("Intro", "Opening")).await;
    // The reload hasn't been applied in the editor: the disk is newer and is what an agent reads and edits.
    ask(&rig, "EditText", edit("Opening", "Start")).await;
    assert!(rig.read("main.tex").contains("\\section{Start}"));
    let read = ask(
        &rig,
        "ReadText",
        json!({ "path": "main.tex", "from": 3, "to": 3 }),
    )
    .await;
    assert!(read["text"].as_str().unwrap().contains("Start"), "{read}");
    let rename = json!({ "kind": "label", "from": "intro", "to": "start" });
    // Made on disk in every file, the shown one too, so none is left half renamed.
    ask(&rig, "AgentRename", rename).await;
    assert!(
        rig.read("main.tex")
            .contains("\\section{Start}\\label{start}")
    );
    assert!(rig.read("ch.tex").contains("\\ref{start}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cant_touch_hidden_files_or_reach_out_of_the_project() {
    let rig = project().await;
    let history = rig.call("SaveVersion", json!({ "name": "Draft" }));
    assert!(history["id"].is_string());
    std::fs::create_dir_all(rig.root().join(".git")).unwrap();
    std::fs::write(rig.root().join(".git/config"), "[core]\n").unwrap();
    let refused = |command: &str, args: Value| {
        let asked = rig.sessions.ask(SESSION, command, args);
        async move { asked.await.unwrap_err().kind }
    };
    for path in [
        ".git/config",
        ".claude/settings.json",
        ".texlocal-history/working.json",
        "a/.hidden/x.tex",
    ] {
        let write = json!({ "path": path, "text": "x" });
        assert_eq!(
            refused("WriteText", write).await,
            ErrorKind::Invalid,
            "{path}"
        );
    }
    let moves = [
        (".git", "git"),
        ("main.tex", ".git/main.tex"),
        (".texlocal-history", "h"),
    ];
    for (from, to) in moves {
        let args = json!({ "from": from, "to": to });
        assert_eq!(
            refused("AgentMove", args).await,
            ErrorKind::Invalid,
            "{from} → {to}"
        );
    }
    assert_eq!(
        refused("AgentTrash", json!({ "path": ".git" })).await,
        ErrorKind::Invalid
    );
    let outside = rig.library.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(&outside, rig.root().join("linked")).unwrap();
    let away = json!({ "from": "linked/secret.txt", "to": "got.txt" });
    assert_eq!(refused("AgentMove", away).await, ErrorKind::Invalid);
    let into = json!({ "from": "ch.tex", "to": "linked/ch.tex" });
    assert_eq!(refused("AgentMove", into).await, ErrorKind::Invalid);
    assert_eq!(
        refused("AgentTrash", json!({ "path": "linked/secret.txt" })).await,
        ErrorKind::Invalid
    );
    assert_eq!(
        refused("AgentCreateFolder", json!({ "path": "linked/new" })).await,
        ErrorKind::Invalid
    );
    assert!(outside.join("secret.txt").exists());
    assert_eq!(
        std::fs::read_to_string(rig.root().join(".git/config")).unwrap(),
        "[core]\n"
    );
    let moved = ask(
        &rig,
        "AgentMove",
        json!({ "from": "ch.tex", "to": "chapters/ch.tex" }),
    )
    .await;
    assert_eq!(moved["to"], "chapters/ch.tex");
    assert_eq!(
        ask(&rig, "AgentCreateFolder", json!({ "path": "figures" })).await,
        "figures"
    );
    assert_eq!(rig.call("ListVersions", json!({}))[0]["name"], "Draft");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_outside_next_to_an_agents_edit_still_gets_its_versions() {
    let rig = project().await;
    // Answered after the history has recorded the project as opened.
    reasons(&rig);
    std::fs::write(rig.root().join("refs.bib"), "@misc{theirs}\n").unwrap();
    let write = json!({ "path": "notes.tex", "text": "mine\n" });
    ask(&rig, "WriteText", write).await;
    let reasons = || reasons(&rig);
    common::wait_until("a version of the change from outside", || {
        reasons().contains(&json!("outside"))
    });
    assert!(reasons().contains(&json!("agent")), "{:?}", reasons());
}
