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
