mod common;

use std::time::Duration;

use common::{Rig, SESSION};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;
use texlocal_core::agents::AgentActivity;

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
    for command in [
        "AnswerAgent",
        "SetAgentAccess",
        "ForgetAgentGrants",
        "CheckForUpdate",
    ] {
        let refused = rig.sessions.ask(SESSION, command, json!({})).await;
        assert_eq!(refused.unwrap_err().message.id, "unknown_command");
    }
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

#[tokio::test(flavor = "multi_thread")]
async fn a_build_right_after_a_file_was_written_isnt_outdated_by_that_write() {
    let rig = project().await;
    ask(&rig, "BuildAndWait", json!({})).await;
    let write = json!({ "path": "ch.tex", "text": "Written.\n" });
    ask(&rig, "WriteText", write).await;
    // The watcher has told of the write, and the session is still waiting for the disk to be quiet.
    std::thread::sleep(Duration::from_millis(100));
    let built = ask(&rig, "BuildAndWait", json!({})).await;
    assert_eq!(built["build"]["outdated"], false);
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

fn doing(program: &'static str, activity: Value) -> impl Fn(&Value) -> bool {
    move |e: &Value| {
        e["type"] == "library"
            && e["value"]["type"] == "agents"
            && (e["value"]["value"]["connected"].as_array().unwrap().iter())
                .any(|agent| agent["program"] == program && agent["activity"] == activity)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_calls_show_what_it_is_doing_until_they_are_answered() {
    let rig = project().await;
    let agent = rig.library.service.connect_agent("claude");
    rig.find(doing("claude", Value::Null));
    rig.forget();
    let working = agent.calling(AgentActivity::Working);
    rig.find(doing("claude", json!("working")));
    rig.forget();
    let building = agent.calling(AgentActivity::Compiling);
    rig.find(doing("claude", json!("compiling")));
    rig.forget();
    let also = agent.calling(AgentActivity::Working);
    rig.listen(Duration::from_millis(200));
    assert!(!rig.heard("library"), "{:?}", rig.said());
    drop(building);
    rig.find(doing("claude", json!("working")));
    drop(also);
    rig.forget();
    drop(working);
    rig.find(doing("claude", Value::Null));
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
    // Refused, it is no longer shown as on a project.
    rig.find(|e: &Value| {
        let agents = &e["value"]["value"];
        let agent = &agents["connected"][0];
        e["value"]["type"] == "agents"
            && agents["grants"] != json!([])
            && agent["asking"] == false
            && agent["project"].is_null()
    });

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
async fn cancelling_a_question_cannot_grant_the_next_folder_on_the_connection() {
    let rig = project().await;
    rig.library
        .call("SetAgentAccess", json!({ "access": "whileOpen" }))
        .await;
    let agent = std::sync::Arc::new(rig.library.service.connect_agent("codex"));
    let ask = |folder: std::path::PathBuf| {
        let agent = std::sync::Arc::clone(&agent);
        tokio::spawn(async move { agent.allowed(SESSION, "P", &folder).await })
    };
    let first = ask(rig.root());
    let id = asking_id(&rig.find(asking_at(&rig.root())), "codex");
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let other = rig.library.path("other");
    let next = ask(other.clone());
    let current = asking_id(&rig.find(asking_at(&other)), "codex");
    let stale = json!({ "id": id, "answer": "alwaysAllow" });
    assert_eq!(
        rig.library.refuse("AnswerAgent", stale).await,
        ErrorKind::NotFound
    );
    rig.library
        .call(
            "AnswerAgent",
            json!({ "id": current, "answer": "dontAllow" }),
        )
        .await;
    assert_eq!(next.await.unwrap().unwrap_err().kind, ErrorKind::Denied);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsaved_grant_never_allows_the_agent() {
    let rig = project().await;
    rig.library
        .call("SetAgentAccess", json!({ "access": "whileOpen" }))
        .await;
    let agent = rig.library.service.connect_agent("codex");
    let root = rig.root();
    let waiting = tokio::spawn(async move { agent.allowed(SESSION, "P", &root).await });
    let id = asking_id(&rig.find(asking_about("codex")), "codex");
    std::fs::write(
        rig.library.path("state/.texlocal-app.json"),
        "invalid settings",
    )
    .unwrap();
    let answer = json!({ "id": id, "answer": "alwaysAllow" });
    assert_eq!(
        rig.library.refuse("AnswerAgent", answer).await,
        ErrorKind::Conflict
    );
    assert_eq!(waiting.await.unwrap().unwrap_err().kind, ErrorKind::Denied);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_keeps_the_files_line_ending_and_never_rewrites_lossy_text() {
    let rig = project().await;
    let path = rig.root().join("ch.tex");
    let edit = json!({ "path": "ch.tex", "old": "one", "new": "a\nb", "all": false });
    for ending in ["\r", "\r\n", "\n"] {
        std::fs::write(&path, format!("one{ending}two")).unwrap();
        ask(&rig, "EditText", edit.clone()).await;
        assert_eq!(rig.read("ch.tex"), format!("a{ending}b{ending}two"));
    }
    let bytes = b"one\n\xff\n";
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(refused(&rig, "EditText", edit).await, ErrorKind::Invalid);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let write = json!({ "path": "ch.tex", "text": "new" });
    assert_eq!(
        refused(&rig, "WriteText", write.clone()).await,
        ErrorKind::Invalid
    );
    let big = 21 << 20;
    std::fs::File::create(&path).unwrap().set_len(big).unwrap();
    assert_eq!(refused(&rig, "WriteText", write).await, ErrorKind::Invalid);
    assert_eq!(path.metadata().unwrap().len(), big);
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
async fn an_agent_comments_replies_and_resolves_with_a_version_before_and_the_project_lists_threads()
 {
    let rig = project().await;
    let add = json!({ "path": "ch.tex", "line": 2, "text": "Which\nsection?", "author": "claude" });
    let added = ask(&rig, "AgentAddComment", add).await;
    assert!(added["snapshot"].is_string(), "{added}");
    let note = rig.read("ch.tex").lines().nth(1).unwrap().to_owned();
    let date = note
        .strip_prefix("% NOTE(claude, ")
        .unwrap()
        .strip_suffix("): Which section?")
        .unwrap();
    assert!(date.len() == 10 && date.starts_with("20"), "{note}");

    let reply = json!({ "path": "ch.tex", "line": 2, "text": "The intro.", "author": "codex" });
    assert!(
        ask(&rig, "AgentReplyComment", reply).await["snapshot"].is_null(),
        "one burst"
    );
    let listed = ask(&rig, "Comments", json!({ "path": null })).await;
    assert_eq!(listed[0]["file"], "ch.tex");
    let thread = &listed[0]["threads"][0];
    assert_eq!(
        (&thread["line"], &thread["anchor"], &thread["about"]),
        (&json!(2), &json!(4), &json!("Back to \\ref{intro}."))
    );
    assert_eq!(thread["entries"][1]["author"], "codex");
    rig.section("comments", |files| {
        files[0]["threads"][0]["entries"]
            .as_array()
            .is_some_and(|e| e.len() == 2)
    });
    assert_eq!(
        ask(&rig, "Comments", json!({ "path": "main.tex" })).await,
        json!([])
    );

    let resolve = |line| json!({ "path": "ch.tex", "line": line });
    assert_eq!(
        refused(&rig, "AgentResolveComment", resolve(1)).await,
        ErrorKind::NotFound
    );
    assert_eq!(
        refused(&rig, "AgentResolveComment", resolve(9)).await,
        ErrorKind::NotFound
    );
    let empty = json!({ "path": "ch.tex", "line": 1, "text": " ", "author": "claude" });
    assert_eq!(
        refused(&rig, "AgentAddComment", empty).await,
        ErrorKind::Invalid
    );
    let bib = json!({ "path": "refs.bib", "line": 1, "text": "x", "author": "claude" });
    assert_eq!(
        refused(&rig, "AgentAddComment", bib).await,
        ErrorKind::Invalid
    );
    ask(&rig, "AgentResolveComment", resolve(3)).await;
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_a_comment_into_a_todo_note_and_the_main_file_loads_todonotes() {
    let rig = project().await;
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% TODO: tighten\n", None, false);
    let turned = ask(
        &rig,
        "CommentAsTodo",
        json!({ "path": "ch.tex", "line": 1 }),
    )
    .await;
    assert_eq!(
        (&turned["addedTo"], &turned["needsPackage"]),
        (&json!("main.tex"), &json!(false))
    );
    assert!(turned["edits"].is_null(), "{turned}");
    let mut written = common::names(&turned["written"], "file");
    written.sort();
    assert_eq!(written, ["ch.tex", "main.tex"]);
    assert!(turned["snapshot"].is_string(), "{turned}");
    assert_eq!(rig.read("ch.tex"), format!("\\todo{{tighten}}%\n{CHAPTER}"));
    assert_eq!(
        rig.read("main.tex"),
        MAIN.replace("{article}\n", "{article}\n\\usepackage{todonotes}\n")
    );
    assert_eq!(reasons(&rig)[0], "agent");

    let again = json!({ "path": "ch.tex", "line": 1 });
    assert_eq!(
        refused(&rig, "CommentAsTodo", again).await,
        ErrorKind::NotFound
    );
    let hidden = json!({ "path": ".hidden/ch.tex", "line": 1 });
    assert_eq!(
        refused(&rig, "CommentAsTodo", hidden).await,
        ErrorKind::Invalid
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_replace_all_saves_a_version_only_when_something_matches() {
    let rig = project().await;
    let replace = |query: &str| json!({ "query": query, "replacement": "x", "matchCase": true, "wholeWord": false });
    let before = reasons(&rig);
    let none = ask(&rig, "Replace", replace("absent")).await;
    assert_eq!(
        none,
        json!({ "edits": null, "written": [], "snapshot": null })
    );
    assert_eq!(reasons(&rig), before);
    let some = ask(&rig, "Replace", replace("Back")).await;
    assert!(some["snapshot"].is_string(), "{some}");
    assert_eq!(rig.read("ch.tex"), CHAPTER.replace("Back", "x"));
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
    assert_eq!(reload["agent"], true, "named as an agent's in the undo");
    common::apply(&doc, &reload["edits"][0]);
    assert!(
        doc.with(|source| source.text())
            .contains("\\section{Introduction}")
    );

    let renamed = ask(
        &rig,
        "RenameSymbol",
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
    ask(&rig, "EditText", edit("Opening}", "Start}\\label{new}")).await;
    assert!(rig.read("main.tex").contains("\\section{Start}"));
    let read = ask(
        &rig,
        "ReadText",
        json!({ "path": "main.tex", "from": 3, "to": 3 }),
    )
    .await;
    assert!(read["text"].as_str().unwrap().contains("Start"), "{read}");
    let rename = json!({ "kind": "label", "from": "new", "to": "newer" });
    ask(&rig, "RenameSymbol", rename).await;
    let rename = json!({ "kind": "label", "from": "intro", "to": "start" });
    // Made on disk in every file, the shown one too, so none is left half renamed.
    ask(&rig, "RenameSymbol", rename).await;
    assert!(
        rig.read("main.tex")
            .contains("\\section{Start}\\label{newer}\\label{start}")
    );
    assert!(rig.read("ch.tex").contains("\\ref{start}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cant_touch_hidden_files_or_reach_out_of_the_project() {
    // Prepare the links before watching the project so the fixture itself is not an outside edit.
    let rig = Rig::open_with(&[("main.tex", MAIN), ("ch.tex", CHAPTER)], |library| {
        let root = library.project_root("P");
        let outside = library.path("outside");
        common::write(&root, &[(".git/config", "[core]\n")]);
        common::write(&outside, &[("secret.txt", "secret")]);
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
    })
    .await;
    let history = rig.call("SaveVersion", json!({ "name": "Draft" }));
    assert!(history["id"].is_string());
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
        refused("Trash", json!({ "path": ".git" })).await,
        ErrorKind::Invalid
    );
    for (command, args) in [
        ("Resolve", json!({ "path": "ch.tex", "answer": "revert" })),
        ("AddCitation", json!({ "entry": "@misc{a}" })),
        ("Rename", json!({ "from": ".git", "to": "git" })),
        (
            "CreateEntry",
            json!({ "folder": "", "name": "x", "dir": false }),
        ),
        ("ImportFiles", json!({ "dir": ".git", "paths": [] })),
    ] {
        let asked = rig.sessions.ask(SESSION, command, args).await;
        let said = asked.unwrap_err().message.id;
        assert_eq!(said, "invalid_command", "{command}");
    }
    let outside = rig.library.path("outside");
    rig.open_document("linked/secret.txt");
    assert_eq!(
        refused("ReadText", json!({ "path": "linked/secret.txt" })).await,
        ErrorKind::Invalid
    );
    let search = json!({ "query": "secret", "matchCase": true, "wholeWord": false });
    let found = rig.sessions.ask(SESSION, "Search", search).await.unwrap();
    assert_eq!(found, json!([]), "a search stays in the project too");
    let compare = json!({ "id": history["id"], "path": "linked/secret.txt" });
    assert_eq!(refused("CompareVersion", compare).await, ErrorKind::Invalid);
    let away = json!({ "from": "linked/secret.txt", "to": "got.txt" });
    assert_eq!(refused("AgentMove", away).await, ErrorKind::Invalid);
    let into = json!({ "from": "ch.tex", "to": "linked/ch.tex" });
    assert_eq!(refused("AgentMove", into).await, ErrorKind::Invalid);
    assert_eq!(
        refused("Trash", json!({ "path": "linked/secret.txt" })).await,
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

async fn refused(rig: &Rig, command: &str, args: Value) -> ErrorKind {
    let asked = rig.sessions.ask(SESSION, command, args).await;
    asked.unwrap_err().kind
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_applies_a_builds_fixes_but_never_turns_shell_escape_on() {
    let rig = project().await;
    let shell = json!({ "id": "shellEscape" });
    assert_eq!(
        refused(&rig, "AgentApplyFix", shell.clone()).await,
        ErrorKind::Invalid
    );
    assert_eq!(refused(&rig, "ApplyFix", shell).await, ErrorKind::Invalid);
    let setting = json!({ "patch": { "shellEscape": true } });
    assert_eq!(
        refused(&rig, "SetSettings", setting).await,
        ErrorKind::Invalid
    );
    let bogus = json!({ "id": "run:rm" });
    assert_eq!(
        refused(&rig, "AgentApplyFix", bogus).await,
        ErrorKind::Invalid
    );
    let settings = ask(&rig, "ProjectSummary", json!({})).await["settings"].take();
    assert_eq!(settings["shellEscape"], false);

    let added = ask(&rig, "AgentApplyFix", json!({ "id": "package:graphicx" })).await;
    assert_eq!(added["edits"]["written"][0]["file"], "main.tex");
    assert!(added["edits"]["snapshot"].is_string(), "{added}");
    assert!(rig.read("main.tex").contains("\\usepackage{graphicx}"));
    let engine = ask(&rig, "AgentApplyFix", json!({ "id": "engine:xelatex" })).await;
    assert_eq!(engine["edits"], Value::Null);
    let settings = ask(&rig, "ProjectSummary", json!({})).await["settings"].take();
    assert_eq!(
        (&settings["engine"], &settings["shellEscape"]),
        (&json!("xelatex"), &json!(false))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_imports_files_into_folders_it_may_write_and_is_told_of_a_clash() {
    let rig = project().await;
    let from = rig.library.path("from");
    common::write(
        &from,
        &[
            ("plot.png", "png"),
            ("data/a.csv", "1,2\n"),
            ("hidden/.env", "x"),
        ],
    );
    let import = |folder: &str, paths: &[&str], conflict: Value| {
        let paths: Vec<String> = (paths.iter())
            .map(|path| from.join(path).to_string_lossy().into_owned())
            .collect();
        json!({ "folder": folder, "paths": paths, "conflict": conflict })
    };
    let into = import("figures", &["plot.png", "data"], Value::Null);
    let made = ask(&rig, "AgentImportFiles", into).await;
    assert_eq!(
        made["paths"],
        json!(["figures/plot.png", "figures/data/a.csv"])
    );
    assert_eq!(rig.read("figures/data/a.csv"), "1,2\n");

    let again = import("figures", &["plot.png"], Value::Null);
    let clash = ask(&rig, "AgentImportFiles", again).await;
    assert_eq!(clash["paths"], json!([]));
    assert_eq!(clash["existing"][0]["path"], "plot.png");
    let both = import("figures", &["plot.png"], json!("keepBoth"));
    let both = ask(&rig, "AgentImportFiles", both).await;
    assert_eq!(both["paths"], json!(["figures/plot-2.png"]));
    std::fs::write(from.join("plot.png"), "newer").unwrap();
    let replace = import("figures", &["plot.png"], json!("replace"));
    let replaced = ask(&rig, "AgentImportFiles", replace).await;
    assert_eq!(replaced["paths"], json!(["figures/plot.png"]));
    assert_eq!(rig.read("figures/plot.png"), "newer");

    let outside = rig.library.path("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, rig.root().join("linked")).unwrap();
    for folder in [".git", "build", "linked", "figures/plot.png"] {
        let into = import(folder, &["plot.png"], Value::Null);
        assert_eq!(
            refused(&rig, "AgentImportFiles", into).await,
            ErrorKind::Invalid,
            "{folder}"
        );
    }
    let hidden = import("", &["hidden"], Value::Null);
    assert_eq!(
        refused(&rig, "AgentImportFiles", hidden).await,
        ErrorKind::Invalid
    );
    let relative = json!({ "folder": "", "paths": ["plot.png"] });
    assert_eq!(
        refused(&rig, "AgentImportFiles", relative).await,
        ErrorKind::Invalid
    );
    assert!(!rig.root().join("hidden").exists());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_puts_back_only_what_is_in_the_trash_and_only_where_it_may_write() {
    let rig = project().await;
    let trashed = ask(&rig, "Trash", json!({ "path": "ch.tex" })).await;
    let trashed = trashed.as_str().unwrap().to_owned();
    let _trashed = common::Trashed(trashed.clone().into());
    assert!(!rig.root().join("ch.tex").exists());

    let elsewhere = rig.library.path("elsewhere.tex");
    std::fs::write(&elsewhere, "mine").unwrap();
    let taken = json!({ "path": "taken.tex", "trashed": elsewhere });
    assert_eq!(refused(&rig, "PutBack", taken).await, ErrorKind::Invalid);
    assert!(elsewhere.exists() && !rig.root().join("taken.tex").exists());
    let hidden = json!({ "path": ".git/ch.tex", "trashed": trashed });
    assert_eq!(refused(&rig, "PutBack", hidden).await, ErrorKind::Invalid);

    let back = json!({ "path": "ch.tex", "trashed": trashed });
    ask(&rig, "PutBack", back).await;
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_exports_a_zip_only_to_a_new_file() {
    let rig = project().await;
    let dest = rig.library.path("out.zip");
    let export = |dest: &std::path::Path| json!({ "dest": dest, "forArxiv": false });
    ask(&rig, "ExportZip", export(&dest)).await;
    assert!(dest.is_file());
    std::fs::write(&dest, "theirs").unwrap();
    assert_eq!(
        refused(&rig, "ExportZip", export(&dest)).await,
        ErrorKind::Conflict
    );
    let copy = json!({ "dest": dest, "anonymous": false });
    let taken = refused(&rig, "ExportSubmission", copy).await;
    assert_eq!(taken, ErrorKind::Conflict);
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "theirs");
    std::fs::create_dir(rig.root().join(".git")).unwrap();
    let refusals = [
        export("out.zip".as_ref()),
        export(&rig.library.path("out.tar")),
        export(&rig.root().join(".git/out.zip")),
    ];
    for refusal in refusals {
        assert_eq!(
            refused(&rig, "ExportZip", refusal.clone()).await,
            ErrorKind::Invalid,
            "{refusal}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_pdf_of_what_changed_goes_only_to_a_new_pdf_from_a_version_there_is() {
    let rig = project().await;
    let changes = |from: &str, to: &std::path::Path| json!({ "from": from, "to": to });
    let refusals = [
        changes("1", &rig.library.path("changes.zip")),
        changes("1", "changes.pdf".as_ref()),
        changes("not a version", &rig.library.path("changes.pdf")),
    ];
    for refusal in refusals {
        assert_eq!(
            refused(&rig, "ChangesPdf", refusal.clone()).await,
            ErrorKind::Invalid,
            "{refusal}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_looks_up_a_place_in_a_file_open_or_not() {
    let rig = project().await;
    rig.section("outline", |outline| !outline.is_null());
    let look = |path: &str, line: u32, column: u32| json!({ "path": path, "line": line, "column": column });
    // ch.tex isn't open: "Back to \ref{intro}." has the label from column 14.
    let found = ask(&rig, "AgentLookUp", look("ch.tex", 2, 14)).await;
    assert_eq!(
        (&found["kind"], &found["title"]),
        (&json!("label"), &json!("intro"))
    );
    assert_eq!(
        (&found["place"]["file"], &found["place"]["line"]),
        (&json!("main.tex"), &json!(3))
    );
    let open = ask(&rig, "AgentLookUp", look("main.tex", 4, 11)).await;
    assert_eq!(open["title"], "intro");
    let nothing = ask(&rig, "AgentLookUp", look("main.tex", 2, 1)).await;
    assert_eq!(nothing, Value::Null);
    let past = refused(&rig, "AgentLookUp", look("main.tex", 1, 99)).await;
    assert_eq!(past, ErrorKind::Invalid);
}

/// A one-page PDF 200 by 100 points that draws `content`, with Helvetica as `/F1`, and `title` in its metadata.
fn pdf(content: &str, title: &str) -> String {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{content}endstream",
            content.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        format!("<< /Title ({title}) >>"),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (n, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", n + 1));
    }
    let xref = pdf.len();
    let size = objects.len() + 1;
    pdf.push_str(&format!("xref\n0 {size}\n0000000000 65535 f \n"));
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {size} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    ));
    pdf
}

/// A black box 50 by 30 points whose top-left corner is at x 10, y 60.
fn box_pdf() -> String {
    pdf("0 0 0 rg 10 10 50 30 re f\n", "A box")
}

/// The width and height a base64 PNG's header gives.
fn png_size(base64: &str) -> (u32, u32) {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD;
    let bytes = bytes.decode(&base64[..32]).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let number = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (number(16), number(20))
}

fn on_path(tool: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| dir.join(tool).is_file())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_or_a_region_of_it_is_rendered_as_a_png() {
    let unbuilt = project().await;
    let page = json!({ "page": 1 });
    let asked = refused(&unbuilt, "PageImage", page.clone()).await;
    assert_eq!(asked, ErrorKind::NotFound);
    drop(unbuilt);

    let pdf = box_pdf();
    let rig = Rig::open(&[("main.tex", MAIN), ("build/main.pdf", &pdf)]).await;
    // A Mac renders with CoreGraphics; elsewhere Poppler does, when it is installed.
    if !cfg!(target_os = "macos") && !(on_path("pdftoppm") && on_path("pdfinfo")) {
        let asked = rig.sessions.ask(SESSION, "PageImage", page).await;
        assert!(asked.unwrap_err().message.text.contains("Poppler"));
        return;
    }
    let whole = ask(&rig, "PageImage", json!({ "page": 1, "scale": 1.0 })).await;
    assert_eq!(
        (&whole["pageWidth"], &whole["pageHeight"]),
        (&json!(200.0), &json!(100.0))
    );
    assert_eq!(png_size(whole["png"].as_str().unwrap()), (200, 100));
    let region = json!({ "x": 10.0, "y": 60.0, "width": 50.0, "height": 30.0 });
    let boxed = json!({ "page": 1, "region": region, "scale": 2.0 });
    let boxed = ask(&rig, "PageImage", boxed).await;
    assert_eq!(
        (&boxed["width"], &boxed["height"]),
        (&json!(100), &json!(60))
    );
    assert_eq!(png_size(boxed["png"].as_str().unwrap()), (100, 60));
    let default = ask(&rig, "PageImage", json!({ "page": 1 })).await;
    assert_eq!(default["width"], 1200);
    let missing = json!({ "page": 2 });
    assert_eq!(
        refused(&rig, "PageImage", missing).await,
        ErrorKind::Invalid
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_papers_pdf_anywhere_gives_its_doi_and_title() {
    let rig = project().await;
    let folder = tempfile::tempdir().unwrap();
    let paper = folder.path().join("handbook.pdf");
    let text = "BT /F1 8 Tf 10 50 Td (The DOI Handbook, doi:10.1000/182.) Tj ET\n";
    std::fs::write(&paper, pdf(text, "The DOI Handbook")).unwrap();
    let asked = json!({ "path": paper });
    // A Mac reads it with PDFKit; elsewhere Poppler does, when it is installed.
    if !cfg!(target_os = "macos") && !(on_path("pdftotext") && on_path("pdfinfo")) {
        let refused = rig.sessions.ask(SESSION, "ReferenceInPdf", asked).await;
        assert!(refused.unwrap_err().message.text.contains("Poppler"));
        return;
    }
    let found = ask(&rig, "ReferenceInPdf", asked).await;
    assert_eq!(
        found,
        json!({ "id": "10.1000/182", "title": "The DOI Handbook" })
    );
    let notes = folder.path().join("notes.pdf");
    std::fs::write(&notes, "not a PDF").unwrap();
    for path in [notes, "handbook.pdf".into()] {
        let asked = json!({ "path": path });
        assert_eq!(
            refused(&rig, "ReferenceInPdf", asked).await,
            ErrorKind::Invalid
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cant_read_the_persons_zotero_library() {
    let rig = project().await;
    for (command, asked) in [
        ("FindInZotero", json!({ "query": "waves" })),
        ("AddReference", json!({ "id": "zotero:X42A7DEE" })),
    ] {
        let refused = rig.sessions.ask(SESSION, command, asked).await.unwrap_err();
        assert_eq!(refused.message.id, "zotero_not_for_agents", "{command}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_merges_a_duplicate_tidying_found_and_its_citations_name_the_entry_kept() {
    let twice = "@article{notes, author={A. Lovelace}, year={1843}, title={Notes}}\n";
    let refs = format!("{REFS}\n{twice}");
    let main = MAIN.replace("\\cite{known}", "\\cite{known,notes}");
    let rig = Rig::open(&[
        ("main.tex", &main),
        ("ch.tex", CHAPTER),
        ("refs.bib", &refs),
    ])
    .await;
    rig.section("outline", |outline| !outline.is_null());
    let found = ask(&rig, "TidyBibliography", json!({})).await;
    let duplicate = found
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "duplicate");
    let duplicate = duplicate.unwrap_or_else(|| panic!("{found}"));
    assert_eq!(
        (&duplicate["key"], &duplicate["line"]),
        (&json!("notes"), &json!(3))
    );
    let fix = duplicate["fix"].clone();
    assert_eq!(
        fix,
        json!({ "type": "merge", "value": { "remove": "notes", "keep": "known" } })
    );
    assert_eq!(rig.read("refs.bib"), refs, "tidying only proposes");

    let merged = ask(&rig, "ApplyTidyFix", json!({ "fix": fix })).await;
    assert!(merged["snapshot"].is_string(), "{merged}");
    assert_eq!(rig.read("refs.bib"), REFS);
    assert!(rig.read("main.tex").contains("\\cite{known,known}"));
    assert_eq!(reasons(&rig).iter().filter(|r| *r == "agent").count(), 1);
    assert_eq!(
        refused(&rig, "ApplyTidyFix", json!({ "fix": fix })).await,
        ErrorKind::Conflict
    );

    let rename = json!({ "type": "rename", "value": { "from": "known", "to": "lovelace1843" } });
    ask(&rig, "ApplyTidyFix", json!({ "fix": rename })).await;
    assert!(rig.read("refs.bib").starts_with("@article{lovelace1843,"));
    assert!(
        rig.read("main.tex")
            .contains("\\cite{lovelace1843,lovelace1843}")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_of_entries_that_arent_the_same_work_is_refused_and_changes_nothing() {
    let other = "@book{other, author={Alan Turing}, year={1936}, title={Computable Numbers}}\n";
    let refs = format!("{REFS}{other}");
    let rig = Rig::open(&[("main.tex", MAIN), ("refs.bib", &refs)]).await;
    let merge = json!({ "type": "merge", "value": { "remove": "other", "keep": "known" } });
    assert_eq!(
        refused(&rig, "ApplyTidyFix", json!({ "fix": merge })).await,
        ErrorKind::Conflict
    );
    assert_eq!(rig.read("refs.bib"), refs);
    assert!(!reasons(&rig).contains(&json!("agent")));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_imports_a_library_skipping_what_the_bibliography_has_and_freeing_clashing_keys() {
    let rig = project().await;
    rig.section("outline", |outline| !outline.is_null());
    let folder = tempfile::tempdir().unwrap();
    let library = folder.path().join("Exported Items.bib");
    std::fs::write(
        &library,
        "@book{lovelace, author={Lovelace, Ada}, year={1843}, title={{Notes}}}\n\
         @book{known, author={Alan Turing}, year={1936}, title={Computable Numbers}}\n\
         @misc{knuth1984, author={Donald Knuth}, year={1984}, title={Literate Programming}}\n",
    )
    .unwrap();
    let imported = ask(&rig, "ImportReferences", json!({ "path": library })).await;
    assert_eq!(imported["file"], "refs.bib");
    assert_eq!(imported["added"], json!(["knowna", "knuth1984"]));
    assert_eq!(
        imported["renamed"],
        json!([{ "from": "known", "to": "knowna" }])
    );
    assert_eq!(
        imported["skipped"],
        json!([{ "key": "lovelace", "inBibliography": "known" }])
    );
    assert!(imported["edits"]["snapshot"].is_string(), "{imported}");
    let refs = rig.read("refs.bib");
    assert!(refs.starts_with(REFS), "{refs}");
    assert!(
        refs.contains("\n@book{knowna, author={Alan Turing}"),
        "{refs}"
    );

    let again = ask(&rig, "ImportReferences", json!({ "path": library })).await;
    assert_eq!(
        (again["added"].clone(), again["edits"].clone()),
        (json!([]), Value::Null)
    );
    assert_eq!(rig.read("refs.bib"), refs);

    let unknown = folder.path().join("library.txt");
    std::fs::write(&unknown, "text").unwrap();
    let refusals = [
        (unknown, ErrorKind::Invalid),
        ("refs.bib".into(), ErrorKind::Invalid),
        (folder.path().join("missing.bib"), ErrorKind::NotFound),
    ];
    for (path, kind) in refusals {
        let asked = json!({ "path": path });
        assert_eq!(
            refused(&rig, "ImportReferences", asked).await,
            kind,
            "{path:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ris_library_is_read_through_pandoc_keeping_its_dois() {
    let rig = project().await;
    let folder = tempfile::tempdir().unwrap();
    let library = folder.path().join("export.ris");
    let ris = "TY  - JOUR\nAU  - Knuth, Donald E.\nTI  - Literate Programming\nT2  - The Computer Journal\n\
               PY  - 1984\nDO  - 10.1093/comjnl/27.2.97\nER  - \n";
    std::fs::write(&library, ris).unwrap();
    let asked = json!({ "path": library });
    if !common::pandoc() {
        assert_eq!(
            refused(&rig, "ImportReferences", asked).await,
            ErrorKind::NotFound
        );
        return;
    }
    let imported = ask(&rig, "ImportReferences", asked).await;
    assert_eq!(imported["added"], json!(["knuth1984literate"]));
    let refs = rig.read("refs.bib");
    assert!(refs.contains("doi = {10.1093/comjnl/27.2.97}"), "{refs}");
    assert!(refs.contains("journal = {The Computer Journal}"), "{refs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_tagging_on_in_the_main_file_on_disk_with_a_version_before() {
    let rig = project().await;
    rig.open_document("main.tex");
    let report = ask(&rig, "TaggingReport", json!({})).await;
    assert_eq!(report["tagging"], "off");
    let on = ask(&rig, "SetTagging", json!({ "on": true })).await;
    assert_eq!(on["edits"], Value::Null);
    assert_eq!(on["written"], json!([{ "file": "main.tex", "count": 1 }]));
    let tagged = format!("\\DocumentMetadata{{tagging=on}}\n{MAIN}");
    assert_eq!(rig.read("main.tex"), tagged);
    let versions = ask(&rig, "ListVersions", json!({})).await;
    assert_eq!(versions[0]["reason"], "agent");
    let again = ask(&rig, "SetTagging", json!({ "on": true })).await;
    assert_eq!(again["written"], json!([]));
    ask(&rig, "SetTagging", json!({ "on": false })).await;
    assert_eq!(rig.read("main.tex"), MAIN);
}
