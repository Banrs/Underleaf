//! An agent's client reaching a project open in the app, through the `texlocal-mcp` helper as a client starts it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rmcp::RoleClient;
use rmcp::model::{CallToolRequestParams, CallToolResult, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use serde_json::{Value, json};
use tempfile::TempDir;
use texlocal_core::service::Service;
use texlocal_core::session::Sessions;

const MAIN: &str = "\\documentclass{article}
\\begin{document}
\\section{Intro}\\label{intro}
See \\ref{intro} and \\cite{known}.
\\bibliography{refs}
\\end{document}
";
const REFS: &str = "@article{known, author={Ada Lovelace}, year={1843}, title={Notes}}\n";
const SESSION: u64 = 1;

struct App {
    _dir: TempDir,
    sessions: Arc<Sessions>,
    root: PathBuf,
    socket: PathBuf,
    agents: Arc<Mutex<Value>>,
}

fn wait_until(why: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{why}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Applies a change on disk to an open document as the app's editor does, taking the edit the session asks for.
fn reload(sessions: &Weak<Sessions>, said: &Value) {
    let event = &said["value"]["event"];
    if said["type"] != "event" || event["type"] != "reload" {
        return;
    }
    let Some(sessions) = sessions.upgrade() else {
        return;
    };
    let session = said["value"]["session"].as_u64().unwrap();
    let reload = &event["value"];
    let path = reload["path"].as_str().unwrap();
    let Some(doc) = sessions.document(session, path) else {
        return;
    };
    for edit in reload["edits"].as_array().unwrap().iter().rev() {
        let at = |key: &str| edit[key].as_u64().unwrap() as u32;
        let text = edit["text"].as_str().unwrap();
        doc.edit(at("start"), at("length"), text, None, false);
    }
}

/// Answers each question the app asks about an agent as the person at the Mac would, or leaves it unanswered given no
/// answer, keeping the agents the app last published. Takes the edits the session asks the editor to make, as the app
/// does.
fn answer_agents(
    service: Arc<Service>,
    said: Receiver<String>,
    answer: Option<&'static str>,
    agents: Arc<Mutex<Value>>,
    sessions: Weak<Sessions>,
) {
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let mut sessions_opened = SESSION;
        for said in said {
            let said: Value = serde_json::from_str(&said).unwrap();
            reload(&sessions, &said);
            // Opens the project an agent asks for, as the app does.
            if said["type"] == "agentOpen"
                && let Some(sessions) = sessions.upgrade()
            {
                sessions_opened += 1;
                let opening = json!({ "id": said["value"]["id"], "autoCompile": false });
                let _entered = runtime.enter();
                sessions.send_to(
                    100 + sessions_opened,
                    sessions_opened,
                    "OpenProject",
                    opening,
                );
            }
            if said["type"] != "library" || said["value"]["type"] != "agents" {
                continue;
            }
            *agents.lock().unwrap() = said["value"]["value"].clone();
            let Some(answer) = answer else { continue };
            for agent in said["value"]["value"]["connected"].as_array().unwrap() {
                if agent["asking"] == true {
                    let args = json!({ "id": agent["id"], "answer": answer });
                    let _ = runtime.block_on(service.call("AnswerAgent", args));
                }
            }
        }
    });
}

impl App {
    async fn open(access: &str, answer: Option<&'static str>) -> Self {
        Self::built(access, answer, None).await
    }

    /// Opens the project with the PDF given as its last build's.
    async fn built(access: &str, answer: Option<&'static str>, pdf: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (data, state) = (dir.path().join("data"), dir.path().join("state"));
        std::fs::create_dir(&data).unwrap();
        std::fs::create_dir(&state).unwrap();
        let service = Arc::new(Service::new(data, state.clone(), None));
        let made = service
            .call("CreateProject", json!({ "name": "P", "template": "blank" }))
            .await;
        let id = made.unwrap()["id"].as_str().unwrap().to_owned();
        let root = service.project(&id).unwrap().root;
        std::fs::write(root.join("main.tex"), MAIN).unwrap();
        std::fs::write(root.join("refs.bib"), REFS).unwrap();
        if let Some(pdf) = pdf {
            std::fs::create_dir(root.join("build")).unwrap();
            std::fs::write(root.join("build/main.pdf"), pdf).unwrap();
        }
        let (tx, said) = channel();
        let tx = std::sync::Mutex::new(tx);
        let listener = Box::new(move |said: String| drop(tx.lock().unwrap().send(said)));
        let sessions = Arc::new(Sessions::new(Arc::clone(&service), listener));
        let agents = Arc::default();
        let editor = Arc::downgrade(&sessions);
        answer_agents(
            Arc::clone(&service),
            said,
            answer,
            Arc::clone(&agents),
            editor,
        );
        let opening = json!({ "id": id, "autoCompile": false });
        sessions.send_to(1, SESSION, "OpenProject", opening);
        wait_until("the project opens", || !sessions.open_projects().is_empty());
        service
            .call("SetAgentAccess", json!({ "access": access }))
            .await
            .unwrap();
        let folder = texlocal_mcp::folder(&state);
        texlocal_mcp::start(Arc::clone(&sessions), folder.clone());
        let socket = folder.join(texlocal_mcp::SOCKET_FILE);
        if access != "never" {
            wait_until("the app listens", || socket.exists());
        }
        App {
            _dir: dir,
            agents,
            sessions,
            root,
            socket,
        }
    }

    async fn set_access(&self, access: &str) {
        let service = self.sessions.service();
        service
            .call("SetAgentAccess", json!({ "access": access }))
            .await
            .unwrap();
    }
}

type Client = RunningService<RoleClient, ()>;

/// Starts the helper as a client does, in the given folder, and connects to it with the given lifecycle.
async fn agent(socket: &Path, cwd: &Path, modern: bool) -> Client {
    let helper =
        tokio::process::Command::new(env!("CARGO_BIN_EXE_texlocal-mcp")).configure(|cmd| {
            cmd.env("TEXLOCAL_STATE", socket.parent().unwrap().parent().unwrap())
                .env_remove("CLAUDE_PROJECT_DIR")
                .current_dir(cwd);
        });
    let transport = TokioChildProcess::new(helper).unwrap();
    let lifecycle = if modern {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![ProtocolVersion::V_2026_07_28],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    ().serve_with_lifecycle(transport, lifecycle).await.unwrap()
}

async fn call(client: &Client, tool: &str, args: Value) -> CallToolResult {
    let Value::Object(args) = args else { panic!() };
    let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(args);
    client.call_tool(params).await.unwrap()
}

fn text(result: &CallToolResult) -> String {
    let text = result.content.iter().filter_map(|block| block.as_text());
    text.map(|text| text.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

#[track_caller]
fn ok(result: &CallToolResult) -> String {
    assert_ne!(result.is_error, Some(true), "{}", text(result));
    text(result)
}

#[track_caller]
fn refused(result: &CallToolResult) -> String {
    assert_eq!(result.is_error, Some(true), "{}", text(result));
    text(result)
}

fn names(tools: &[rmcp::model::Tool]) -> Vec<String> {
    tools.iter().map(|tool| tool.name.to_string()).collect()
}

fn tools() -> Vec<Value> {
    let listed = texlocal_mcp::offline()["tools"]["tools"].take();
    let listed = listed.as_array().unwrap().iter();
    listed.map(|tool| tool["name"].clone()).collect()
}

async fn reads_the_project(modern: bool) {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, modern).await;
    assert_eq!(names(&client.list_all_tools().await.unwrap()), tools());
    let info = client.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "texlocal");

    let project = ok(&call(&client, "project", json!({})).await);
    assert!(project.starts_with("“P” at "), "{project}");
    assert!(
        project.contains("Main file main.tex, built with pdfLaTeX"),
        "{project}"
    );
    let listed = ok(&call(&client, "projects", json!({})).await);
    assert!(
        listed.contains("used when no project is named)"),
        "{listed}"
    );

    let read = call(
        &client,
        "read_file",
        json!({ "path": "main.tex", "from": 3, "to": 3 }),
    )
    .await;
    assert_eq!(
        ok(&read),
        "main.tex, lines 3–3 of 6:\n3\t\\section{Intro}\\label{intro}\nLines 4–6 follow: read on from line 4."
    );
    assert_eq!(read.structured_content.unwrap()["lines"], 6);
    let labels = ok(&call(&client, "labels", json!({})).await);
    assert_eq!(
        labels,
        "1 label:\nintro (Intro): defined at main.tex:3; referred to at main.tex:4"
    );
    let citations = ok(&call(&client, "citations", json!({ "key": "known" })).await);
    assert!(
        citations.contains("defined at refs.bib:1; cited at main.tex:4"),
        "{citations}"
    );
    let outline = ok(&call(&client, "outline", json!({})).await);
    assert!(
        outline.ends_with("\nIntro (Section, main.tex:3)"),
        "{outline}"
    );
    let found = ok(&call(&client, "search", json!({ "query": "intro", "limit": 1 })).await);
    assert!(
        found.starts_with("2 matches for “intro”:\nmain.tex:3:10: "),
        "{found}"
    );
    assert!(
        found.ends_with("Showing 1–1 of 2; call again with offset 1 for the rest."),
        "{found}"
    );
    let issues = ok(&call(&client, "diagnostics", json!({})).await);
    assert!(
        issues.starts_with("Not built since the project opened."),
        "{issues}"
    );

    // The project has no SyncTeX until it builds. A machine with TeX can answer this after compile.
    refused(&call(&client, "page_lines", json!({ "page": 1 })).await);
    let at = json!({ "file": "main.tex", "line": 3 });
    let unbuilt = refused(&call(&client, "pdf_location", at).await);
    assert_eq!(unbuilt, "No compiled PDF yet");
    let at = json!({ "page": 1, "x": 10, "y": 10 });
    let unbuilt = refused(&call(&client, "source_location", at).await);
    assert_eq!(unbuilt, "No compiled PDF yet");
    let built = call(&client, "compile", json!({ "wait_seconds": 120 })).await;
    let built = ok(&built);
    assert!(built.starts_with("The last build"), "{built}");
    let stopped = ok(&call(&client, "stop_compile", json!({})).await);
    assert_eq!(stopped, "Stopped the build, if one was going.");
    let elsewhere = refused(&call(&client, "outline", json!({ "project": "Q" })).await);
    assert_eq!(elsewhere, "“Q” isn’t open in TeXLocal. Open now: “P”.");
    let bad = client
        .call_tool(CallToolRequestParams::new("read_file"))
        .await;
    assert!(
        bad.is_err(),
        "a call without its arguments is the client's mistake"
    );
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reads_the_open_project_through_the_helper() {
    reads_the_project(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_on_the_stateless_protocol_reads_it_too() {
    reads_the_project(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_changes_the_project_through_the_helper_with_a_version_before() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let tools = client.list_all_tools().await.unwrap();
    let annotated = |name: &str| {
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        tool.annotations.clone().unwrap()
    };
    assert_eq!(annotated("versions").read_only_hint, Some(true));
    let write = annotated("write_file");
    assert_eq!(
        (
            write.read_only_hint,
            write.destructive_hint,
            write.idempotent_hint
        ),
        (Some(false), Some(true), Some(true))
    );
    assert_eq!(annotated("add_reference").open_world_hint, Some(true));
    assert_eq!(annotated("create_folder").destructive_hint, Some(false));

    let written = call(
        &client,
        "write_file",
        json!({ "path": "notes/todo.tex", "text": "first\nsecond\n" }),
    )
    .await;
    let said = ok(&written);
    assert!(
        said.starts_with("Wrote notes/todo.tex.\nVersion "),
        "{said}"
    );
    assert!(
        said.ends_with(" holds the files as they were; restore_version undoes this."),
        "{said}"
    );
    let version = written.structured_content.unwrap()["snapshot"]
        .as_str()
        .unwrap()
        .to_owned();
    let changes = json!({ "version": version, "path": app.root.join("changes.txt") });
    let not_pdf = refused(&call(&client, "changes_pdf", changes).await);
    assert!(not_pdf.ends_with("changes.txt” isn’t a full path ending in .pdf."));
    let read = call(&client, "read_file", json!({ "path": "notes/todo.tex" })).await;
    assert_eq!(
        ok(&read),
        "notes/todo.tex, lines 1–2 of 2:\n1\tfirst\n2\tsecond"
    );

    let project = ok(&call(&client, "project", json!({})).await);
    assert!(project.contains("Shown: main.tex"), "{project}");
    let edit =
        |old: &str, new: &str| json!({ "path": "main.tex", "old_text": old, "new_text": new });
    let edited = ok(&call(&client, "edit_file", edit("{Intro}", "{Introduction}")).await);
    assert!(
        edited.starts_with("Replaced 1 place in main.tex.\nPart of this agent's current burst"),
        "{edited}"
    );
    let on_disk = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    assert!(on_disk.contains("\\section{Introduction}"), "{on_disk}");
    let read = call(
        &client,
        "read_file",
        json!({ "path": "main.tex", "from": 3, "to": 3 }),
    )
    .await;
    assert!(ok(&read).contains("\\section{Introduction}"));
    let ambiguous = refused(&call(&client, "edit_file", edit("intro", "start")).await);
    assert_eq!(
        ambiguous,
        "The text to replace is in “main.tex” 2 times. Give more of the text around it, or replace them all."
    );

    let compared = call(
        &client,
        "compare_version",
        json!({ "id": version, "path": "main.tex" }),
    )
    .await;
    let compared = ok(&compared);
    assert!(
        compared.contains(
            "\n- \\section{Intro}\\label{intro}\n+ \\section{Introduction}\\label{intro}"
        ),
        "{compared}"
    );
    let versions = ok(&call(&client, "versions", json!({})).await);
    assert!(
        versions.contains(&format!("{version}: ")) && versions.contains("Before an Agent’s Edits"),
        "{versions}"
    );
    let restored = call(
        &client,
        "restore_version",
        json!({ "id": version, "paths": ["main.tex"] }),
    )
    .await;
    let restored = ok(&restored);
    assert!(
        restored.starts_with(&format!(
            "Put back main.tex as version {version} has them.\nVersion "
        )),
        "{restored}"
    );
    wait_until("main.tex is as it was", || {
        std::fs::read_to_string(app.root.join("main.tex")).unwrap() == MAIN
    });

    let Value::Object(shell) = json!({ "engine": "xelatex", "shell_escape": true }) else {
        panic!()
    };
    let shell = CallToolRequestParams::new("settings").with_arguments(shell);
    let shell = client.call_tool(shell).await;
    assert!(shell.is_err(), "shell escape is no setting of an agent's");
    let engine = ok(&call(&client, "settings", json!({ "engine": "xelatex" })).await);
    assert_eq!(
        engine,
        "Changed. Main file main.tex, built with XeLaTeX; shell escape off; stopping at the first error off."
    );

    refused(&call(&client, "settings", json!({})).await);
    let rename = json!({ "kind": "label", "from": "intro", "to": "start" });
    let renamed = ok(&call(&client, "rename_symbol", rename).await);
    assert!(
        renamed.starts_with("Renamed the label “intro” to “start” in main.tex (2 places)."),
        "{renamed}"
    );
    let nothing = json!({ "query": "absent", "replacement": "x" });
    let nothing = ok(&call(&client, "replace_all", nothing).await);
    assert_eq!(nothing, "Nothing matches “absent”, so nothing changed.");
    let saved = ok(&call(&client, "save_version", json!({ "name": "Draft" })).await);
    assert!(saved.ends_with(", “Draft”."), "{saved}");

    let shown = ok(&call(&client, "show", json!({ "path": "refs.bib" })).await);
    assert_eq!(shown, "TeXLocal shows refs.bib.");
    let project = ok(&call(&client, "project", json!({})).await);
    assert!(project.contains("Shown: refs.bib"), "{project}");
    let made = ok(&call(&client, "create_folder", json!({ "path": "figures" })).await);
    assert_eq!(made, "Made the folder figures.");
    let moved = call(
        &client,
        "move",
        json!({ "from": "notes/todo.tex", "to": "figures/todo.tex" }),
    )
    .await;
    assert!(ok(&moved).starts_with("Moved notes/todo.tex to figures/todo.tex."));
    assert!(app.root.join("figures/todo.tex").is_file());
    // Nothing is made or moved out of the project through a link.
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), app.root.join("away")).unwrap();
    let out = json!({ "from": "figures/todo.tex", "to": "away/todo.tex" });
    assert_eq!(
        refused(&call(&client, "move", out).await),
        "“away/todo.tex” leads out of the project through a link, so it is out of an agent’s reach."
    );
    // Nor anything hidden.
    let hidden = json!({ "path": ".git/config", "text": "[core]\n" });
    let hidden = refused(&call(&client, "write_file", hidden).await);
    assert_eq!(
        hidden,
        "“.git/config” isn’t among the project’s files, so it is out of an agent’s reach."
    );
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_the_person_doesnt_allow_is_told_so() {
    let app = App::open("whileOpen", Some("dontAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let told = refused(&call(&client, "outline", json!({})).await);
    assert!(
        told.starts_with("TeXLocal didn’t allow this agent to use “P”."),
        "{told}"
    );
    client.cancel().await.unwrap();
}

async fn closed(modern: bool) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("agents/mcp.sock");
    let client = agent(&socket, dir.path(), modern).await;
    assert_eq!(names(&client.list_all_tools().await.unwrap()), tools());
    let told = refused(&call(&client, "outline", json!({})).await);
    assert_eq!(told, texlocal_mcp::CLOSED);
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_app_is_closed_the_helper_lists_the_tools_and_says_to_open_it() {
    closed(false).await;
    closed(true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_helper_reaches_the_app_once_it_lets_agents_in_and_loses_it_when_it_stops() {
    let app = App::open("never", Some("alwaysAllow")).await;
    assert!(!app.socket.exists());
    let client = agent(&app.socket, &app.root, false).await;
    assert_eq!(
        refused(&call(&client, "outline", json!({})).await),
        texlocal_mcp::CLOSED
    );

    app.set_access("always").await;
    let always = app.socket.with_file_name(texlocal_mcp::ALWAYS_FILE);
    wait_until("the app listens and lets agents start it", || {
        app.socket.exists() && always.is_file()
    });
    let outline = ok(&call(&client, "outline", json!({})).await);
    assert!(
        outline.ends_with("Intro (Section, main.tex:3)"),
        "{outline}"
    );

    app.set_access("whileOpen").await;
    wait_until("agents may no longer start the app", || !always.exists());
    ok(&call(&client, "outline", json!({})).await);

    app.set_access("never").await;
    wait_until("the socket goes", || !app.socket.exists());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let told = call(&client, "outline", json!({})).await;
        if text(&told) == texlocal_mcp::CLOSED {
            break;
        }
        assert!(Instant::now() < deadline, "{}", text(&told));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_goes_while_the_app_asks_about_it_is_no_longer_connected() {
    let app = App::open("whileOpen", None).await;
    let client = agent(&app.socket, &app.root, false).await;
    let connected = || {
        app.agents.lock().unwrap()["connected"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let asking = tokio::spawn({
        let params = CallToolRequestParams::new("outline");
        let peer = client.peer().clone();
        async move { peer.call_tool(params).await }
    });
    wait_until("the app asks about the agent", || {
        connected().iter().any(|agent| agent["asking"] == true)
    });
    client.cancel().await.unwrap();
    assert!(asking.await.unwrap().is_err());
    wait_until("the agent goes", || connected().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_lists_the_projects_and_opens_and_makes_them() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let listed = ok(&call(&client, "projects", json!({})).await);
    assert!(
        listed.starts_with("Projects TeXLocal knows:\n- “P” at ")
            && listed.ends_with("(open now, used when no project is named)"),
        "{listed}"
    );
    let made = call(
        &client,
        "new_project",
        json!({ "name": "Q", "template": "article" }),
    )
    .await;
    assert!(
        ok(&made).starts_with("Made and opened “Q” at "),
        "{}",
        text(&made)
    );
    assert_eq!(app.sessions.open_projects().len(), 2);
    let again = ok(&call(&client, "open_project", json!({ "project": "Q" })).await);
    assert_eq!(again, "“Q” is open in TeXLocal already.");
    let unknown = refused(&call(&client, "open_project", json!({ "project": "Nope" })).await);
    assert!(unknown.starts_with("No project in TeXLocal's library is named “Nope”."));
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("paper.tex"), MAIN).unwrap();
    let zip = folder.path().join("paper.zip");
    std::fs::write(&zip, "PK").unwrap();
    let not_opened = refused(&call(&client, "open_project", json!({ "project": zip })).await);
    assert!(
        not_opened.ends_with("which is for the person using TeXLocal to do."),
        "{not_opened}"
    );
    assert_eq!(app.sessions.open_projects().len(), 2);
    let link = folder.path().join("link.tex");
    std::os::unix::fs::symlink(&zip, &link).unwrap();
    let linked = refused(&call(&client, "open_project", json!({ "project": link })).await);
    assert!(
        linked.ends_with("which is for the person using TeXLocal to do."),
        "{linked}"
    );
    let path = folder.path().to_string_lossy();
    let opened = ok(&call(&client, "open_project", json!({ "project": path })).await);
    assert!(opened.starts_with("Opened “"), "{opened}");
    assert_eq!(app.sessions.open_projects().len(), 3);
    let listed = ok(&call(&client, "projects", json!({})).await);
    assert!(
        listed.contains("(opened where it is, open now)"),
        "{listed}"
    );
    // A tool still works on the project the agent's folder is in.
    let outline = ok(&call(&client, "outline", json!({})).await);
    assert!(
        outline.ends_with("Intro (Section, main.tex:3)"),
        "{outline}"
    );
    let made = ok(&call(&client, "outline", json!({ "project": "Q" })).await);
    assert!(made.contains("Introduction"), "{made}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_project_must_match_one_open_name_or_folder() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("P");
    let chapter = other.join("chapter");
    std::fs::create_dir_all(&chapter).unwrap();
    std::fs::write(other.join("main.tex"), MAIN).unwrap();
    let client = agent(&app.socket, &chapter, false).await;
    ok(&call(&client, "open_project", json!({ "project": other })).await);
    let write =
        |project: Value| json!({ "project": project, "path": "notes.tex", "text": "draft" });
    let why = refused(&call(&client, "write_file", write(json!("P"))).await);
    assert!(why.contains("More than one project is named"), "{why}");
    refused(&call(&client, "write_file", write(json!(chapter))).await);
    assert!(!other.join("notes.tex").exists());
    ok(&call(&client, "write_file", write(json!(other))).await);
    let notes = ok(&call(&client, "read_file", json!({ "path": "notes.tex" })).await);
    assert!(notes.ends_with("draft"));
    assert!(!app.root.join("notes.tex").exists());

    // A nested project cannot open alongside its parent. Report the conflict without waiting for a window.
    std::fs::write(chapter.join("main.tex"), "Nested project").unwrap();
    let why = refused(&call(&client, "open_project", json!({ "project": chapter })).await);
    assert!(why.contains("Close “P” first"), "{why}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_fixes_looks_up_and_imports_but_never_turns_shell_escape_on() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let look = json!({ "path": "main.tex", "line": 4, "column": 10 });
    let found = ok(&call(&client, "look_up", look).await);
    assert!(
        found.starts_with("The label “intro”, defined at main.tex:3"),
        "{found}"
    );

    let shell = refused(&call(&client, "apply_fix", json!({ "id": "shellEscape" })).await);
    assert_eq!(
        shell,
        "Shell escape lets a build run programs, so only the person using TeXLocal can turn it on."
    );
    let added = call(&client, "apply_fix", json!({ "id": "package:graphicx" })).await;
    assert!(
        ok(&added).starts_with("Applied package:graphicx in main.tex."),
        "{}",
        text(&added)
    );

    let from = tempfile::tempdir().unwrap();
    let figure = from.path().join("plot.png");
    std::fs::write(&figure, "png").unwrap();
    let import = |conflict: Option<&str>| json!({ "paths": [figure], "folder": "figures", "conflict": conflict });
    let copied = ok(&call(&client, "import_files", import(None)).await);
    assert_eq!(copied, "Copied figures/plot.png into the project.");
    let clash = refused(&call(&client, "import_files", import(None)).await);
    assert!(
        clash.starts_with("Nothing was copied: the project has plot.png already."),
        "{clash}"
    );
    let both = ok(&call(&client, "import_files", import(Some("keep_both"))).await);
    assert_eq!(
        both,
        "Copied figures/plot-2.png into the project.\nNamed apart from files already there: plot.png as \
         plot-2.png."
    );

    let trashed = call(&client, "trash", json!({ "path": "figures/plot-2.png" })).await;
    let said = ok(&trashed);
    let trashed = trashed.structured_content.unwrap()["trashed"].clone();
    assert!(said.contains(trashed.as_str().unwrap()), "{said}");
    let back = json!({ "path": "figures/plot-2.png", "trashed": trashed });
    let back = ok(&call(&client, "put_back", back).await);
    assert_eq!(back, "Put figures/plot-2.png back from the Trash.");
    assert!(app.root.join("figures/plot-2.png").is_file());

    let zip = json!({ "dest": from.path().join("P.zip"), "for_arxiv": true });
    ok(&call(&client, "export_zip", zip).await);
    assert!(from.path().join("P.zip").is_file());
    let copy = json!({ "path": from.path().join("sub.zip"), "anonymous": true });
    let copy = ok(&call(&client, "export_submission", copy).await);
    assert!(copy.contains("sub.zip, holding main.tex and refs.bib."));
    std::fs::write(figure.with_extension("bib"), "@book{knuth, title={TeX}}\n").unwrap();
    let library = json!({ "path": figure.with_extension("bib") });
    assert!(ok(&call(&client, "import_references", library).await).contains("keys: knuth."));
    let unbuilt = refused(&call(&client, "page_image", json!({ "page": 1 })).await);
    assert_eq!(unbuilt, "No compiled PDF yet");

    let paper = json!({ "path": figure });
    let not_pdf = refused(&call(&client, "reference_in_pdf", paper).await);
    assert_eq!(not_pdf, "“plot.png” isn’t a PDF.");
    let nothing = refused(&call(&client, "find_reference", json!({ "query": " " })).await);
    assert_eq!(
        nothing,
        "Give some words of the title or the authors to find."
    );
    let no_id = refused(&call(&client, "add_reference", json!({ "id": " " })).await);
    assert_eq!(no_id, "“” isn’t a DOI or an arXiv identifier.");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_tidies_the_bibliography_by_applying_a_fix_it_was_shown() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let twice =
        "@article{notes, author={A. Lovelace}, year={1843}, title={Notes}, journal={Taylor}}\n";
    std::fs::write(app.root.join("refs.bib"), format!("{REFS}{twice}")).unwrap();
    let main = MAIN.replace("\\cite{known}", "\\cite{known} and \\cite{notes}");
    std::fs::write(app.root.join("main.tex"), &main).unwrap();
    let client = agent(&app.socket, &app.root, false).await;
    let tidied = call(&client, "tidy_bibliography", json!({})).await;
    let said = ok(&tidied);
    assert!(
        said.contains(
            "refs.bib:2: “notes” is the same work as “known”, on line 1 of refs.bib. Fix {\"type\":\"merge\",\"value\":\
             {\"remove\":\"notes\",\"keep\":\"known\"}}: takes out “notes” and cites “known” in its place."
        ),
        "{said}"
    );
    let findings = tidied.structured_content.unwrap()["findings"].clone();
    let duplicate = findings
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "duplicate");
    let fix = json!({ "fix": duplicate.unwrap()["fix"] });
    let merged = call(&client, "apply_bibliography_fix", fix).await;
    let said = ok(&merged);
    assert!(
        said.starts_with("Took out “notes” and cited “known” in its place, in main.tex (1 place) and refs.bib (1 place).\nVersion "),
        "{said}"
    );
    assert!(merged.structured_content.unwrap()["snapshot"].is_string());
    let main = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    assert!(main.contains("\\cite{known} and \\cite{known}"), "{main}");
    assert_eq!(
        std::fs::read_to_string(app.root.join("refs.bib")).unwrap(),
        REFS
    );
    let versions = ok(&call(&client, "versions", json!({})).await);
    assert!(versions.contains("Before an Agent’s Edits"), "{versions}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_comments_replies_and_resolves_with_a_version_before() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let comment = |line, text: &str, reply| json!({ "path": "main.tex", "line": line, "text": text, "reply": reply });
    let added = call(&client, "add_comment", comment(4, "Cite\nmore?", false)).await;
    let said = ok(&added);
    assert!(
        said.starts_with("Added a comment above line 4 of main.tex.\nVersion "),
        "{said}"
    );
    let main = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    let note = main.lines().nth(3).unwrap();
    assert!(
        note.starts_with("% NOTE(") && note.ends_with("): Cite more?"),
        "{main}"
    );

    let listed = ok(&call(&client, "comments", json!({})).await);
    let author = note
        .strip_prefix("% NOTE(")
        .unwrap()
        .split_once(')')
        .unwrap()
        .0;
    assert_eq!(
        listed,
        format!(
            "1 comment thread:\nmain.tex:4, about line 5: See \\ref{{intro}} and \\cite{{known}}.\n  NOTE {author}: Cite more?"
        )
    );
    let replied = ok(&call(&client, "add_comment", comment(4, "Yes.", true)).await);
    assert!(
        replied.starts_with(
            "Replied to the comment at main.tex:4.\nPart of this agent's current burst"
        ),
        "{replied}"
    );
    let listed = call(&client, "comments", json!({ "path": "main.tex" })).await;
    let threads = listed.structured_content.unwrap()["threads"].clone();
    assert_eq!(threads[0]["entries"][1]["text"], "Yes.");

    let resolve = |line| json!({ "path": "main.tex", "line": line });
    let wrong = refused(&call(&client, "resolve_comment", resolve(3)).await);
    assert!(wrong.contains("has no comment at line 3"), "{wrong}");
    ok(&call(&client, "resolve_comment", resolve(5)).await);
    assert_eq!(
        std::fs::read_to_string(app.root.join("main.tex")).unwrap(),
        MAIN
    );
    assert_eq!(
        ok(&call(&client, "comments", json!({})).await),
        "No comments."
    );
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_a_comment_into_todo_notes_and_the_preamble_loads_the_package() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let comment = json!({ "path": "main.tex", "line": 4, "text": "Cite more?" });
    ok(&call(&client, "add_comment", comment).await);
    let at = json!({ "path": "main.tex", "line": 4 });
    let turned = ok(&call(&client, "comment_as_todo", at.clone()).await);
    assert!(
        turned.starts_with(
            "Turned the comment at main.tex:4 into todonotes notes and added \\usepackage{todonotes} to \
             main.tex.\nPart of this agent's current burst"
        ),
        "{turned}"
    );
    let main = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    let lines: Vec<&str> = main.lines().collect();
    assert_eq!(lines[1], "\\usepackage{todonotes}");
    assert!(
        lines[4].starts_with("\\todo[author={") && lines[4].ends_with("]{Cite more?}%"),
        "{main}"
    );
    let gone = refused(&call(&client, "comment_as_todo", at).await);
    assert!(gone.contains("has no comment at line 4"), "{gone}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_sets_limits_and_reads_the_counts_against_them() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let limits = json!({ "word_limit": 2, "page_limit": 10 });
    let set = ok(&call(&client, "settings", limits).await);
    assert_eq!(
        set,
        "Changed. Main file main.tex, built with pdfLaTeX; shell escape off; stopping at the first error off. \
         Limited to 2 words and 10 pages."
    );
    let outline = call(&client, "outline", json!({})).await;
    let said = ok(&outline);
    assert!(
        said.starts_with("3 words, 1 over the limit of 2.\n"),
        "{said}"
    );
    assert_eq!(
        outline.structured_content.unwrap()["wordLimit"],
        json!({ "limit": 2, "over": 1 })
    );
    let project = ok(&call(&client, "project", json!({})).await);
    assert!(
        project.contains("\n3 words, 1 over the limit of 2.\n"),
        "{project}"
    );
    let cleared = ok(&call(&client, "settings", json!({ "word_limit": 0 })).await);
    assert!(
        cleared.ends_with("stopping at the first error off. Limited to 10 pages."),
        "{cleared}"
    );
    let outline = ok(&call(&client, "outline", json!({})).await);
    assert!(outline.starts_with("3 words.\n"), "{outline}");
    client.cancel().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_tagging_on_and_reads_what_it_doesnt_cover() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let off = ok(&call(&client, "tagging", json!({})).await);
    assert!(
        off.starts_with("Tagging is off: `set_tagging` turns it on in the main file.\n"),
        "{off}"
    );
    assert!(
        off.ends_with("\nEvery graphic has alternative text or is marked as decoration."),
        "{off}"
    );
    let figure = json!({
        "path": "main.tex",
        "old_text": "\\begin{document}\n",
        "new_text": "\\usepackage{graphicx,caption}\n\\begin{document}\n\\includegraphics{plot}\n",
    });
    ok(&call(&client, "edit_file", figure).await);
    let on = ok(&call(&client, "set_tagging", json!({ "on": true })).await);
    assert!(
        on.starts_with(
            "Turned tagging on in main.tex: its \\DocumentMetadata, above \\documentclass, now has tagging=on."
        ),
        "{on}"
    );
    let main = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    assert!(
        main.starts_with("\\DocumentMetadata{tagging=on}\n\\documentclass{article}\n"),
        "{main}"
    );
    let report = call(&client, "tagging", json!({})).await;
    let said = ok(&report);
    assert!(
        said.starts_with(
            "Tagging is on: the main file asks LaTeX to tag the PDF.\n1 package the document loads doesn’t work \
             with tagging, by TeXLocal’s copy of the LaTeX Project’s tagging-status list, read on 2026-12-10:\n  \
             caption (main.tex:3): not compatible yet; an update is expected\n"
        ),
        "{said}"
    );
    assert!(
        said.ends_with(
            "\n1 graphic has no alternative text. Give each `alt={…}` in its options, or `artifact` if it is \
             decoration:\n  main.tex:5: \\includegraphics"
        ),
        "{said}"
    );
    let figures = report.structured_content.unwrap()["figures"].take();
    assert_eq!(
        figures,
        json!([{ "kind": "image", "file": "main.tex", "line": 5 }])
    );
    let again = ok(&call(&client, "set_tagging", json!({ "on": true })).await);
    assert_eq!(again, "Tagging is on already, so nothing changed.");
    let off = ok(&call(&client, "set_tagging", json!({ "on": false })).await);
    assert!(
        off.starts_with(
            "Turned tagging off in main.tex, taking tagging=on out of its \\DocumentMetadata."
        ),
        "{off}"
    );
    let main = std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    assert!(main.starts_with("\\documentclass{article}\n"), "{main}");
    client.cancel().await.unwrap();
}

/// Whether Pandoc 3.1.6 or later is installed for the tests that run it; they pass without it.
fn pandoc() -> bool {
    let said = std::process::Command::new("pandoc")
        .arg("--version")
        .output();
    let said = said.map(|said| String::from_utf8_lossy(&said.stdout).into_owned());
    let found = said.is_ok_and(|said| {
        let version = said.split_whitespace().nth(1).unwrap_or_default();
        let parts = version.split('.').map_while(|part| part.parse().ok());
        parts.collect::<Vec<u32>>() >= vec![3, 1, 6]
    });
    if !found {
        eprintln!("Pandoc 3.1.6 or later isn't installed, so this test checks nothing.");
    }
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_imports_a_document_as_a_project_and_exports_one_to_word() {
    if !pandoc() {
        return;
    }
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let folder = tempfile::tempdir().unwrap();
    let notes = folder.path().join("Notes.html");
    let html =
        "<h1>Notes</h1><p>Some <em>text</em> and <img src=\"elsewhere.png\" alt=\"a plot\">.</p>";
    std::fs::write(&notes, html).unwrap();
    let relative =
        refused(&call(&client, "import_document", json!({ "path": "Notes.html" })).await);
    assert_eq!(relative, "“Notes.html” isn’t a full path.");
    let imported = call(&client, "import_document", json!({ "path": notes })).await;
    let said = ok(&imported);
    assert!(
        said.starts_with("Made and opened “Notes” at ")
            && said.ends_with(
                "Left out of the conversion:\n- Images not stored in the document (1)\nRead `main.tex` and \
                 compile to check the rest."
            ),
        "{said}"
    );
    let left_out = &imported.structured_content.unwrap()["leftOut"];
    let expected = json!([{ "what": "Images not stored in the document", "count": 1 }]);
    assert_eq!(left_out, &expected);
    assert_eq!(app.sessions.open_projects().len(), 2);

    let to = folder.path().join("P.docx");
    let export = json!({ "project": "P", "path": to });
    let exported = ok(&call(&client, "export_docx", export.clone()).await);
    assert_eq!(
        exported,
        format!("Wrote the project to {} as a Word file.", to.display())
    );
    assert!(std::fs::read(&to).unwrap().starts_with(b"PK"));
    let again = refused(&call(&client, "export_docx", export).await);
    assert!(again.ends_with("already exists"), "{again}");
    client.cancel().await.unwrap();
}

/// A one-page PDF, 200 by 100 points.
fn blank_pdf() -> String {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Resources << >> >>",
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (n, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", n + 1));
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    ));
    pdf
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_sees_a_page_as_an_image() {
    // A Mac renders with CoreGraphics; elsewhere Poppler does, when it is installed.
    let renders = cfg!(target_os = "macos")
        || ["pdftoppm", "pdfinfo"].iter().all(|tool| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path).any(|dir| dir.join(tool).is_file())
        });
    let app = App::built("whileOpen", Some("alwaysAllow"), Some(&blank_pdf())).await;
    let client = agent(&app.socket, &app.root, false).await;
    let page = call(&client, "page_image", json!({ "page": 1, "scale": 1 })).await;
    if !renders {
        assert!(refused(&page).contains("Poppler"));
        client.cancel().await.unwrap();
        return;
    }
    assert_eq!(
        ok(&page),
        "Page 1, 200 by 100 points, as a 200 by 100 pixel image, 1.00 pixels to a point."
    );
    let image = page.content.iter().find_map(|block| block.as_image());
    let image = image.expect("the page comes as an image");
    assert_eq!(image.mime_type, "image/png");
    assert!(image.data.starts_with("iVBORw0KGgo"), "a PNG");
    let structured = page.structured_content.unwrap();
    assert_eq!(structured["width"], 200);
    assert!(structured.get("png").is_none());
    let region = json!({ "page": 1, "x": 150, "y": 50 });
    let corner = ok(&call(&client, "page_image", region).await);
    assert!(
        corner.starts_with("The region of page 1 at x 150.0, y 50.0, 50.0 wide and 50.0 high"),
        "{corner}"
    );
    ok(&call(&client, "clean", json!({})).await);
    assert!(!app.root.join("build/main.pdf").exists());
    client.cancel().await.unwrap();
}

/// Runs git in `dir` with only the test's config.
fn git(dir: &Path, config: &Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let ran = (command.env("GIT_CONFIG_GLOBAL", config))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status();
    assert!(ran.unwrap().success(), "git {args:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_commits_pushes_clones_and_pulls_through_a_conflict() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let dir = app._dir.path();
    let (config, remote) = (dir.join("gitconfig"), dir.join("paper.git"));
    let who =
        "[user]\n\tname = Tester\n\temail = tester@example.com\n[init]\n\tdefaultBranch = main\n";
    std::fs::write(&config, who).unwrap();
    app.sessions.service().use_git_config(config.clone());
    git(dir, &config, &["init", "--quiet", "--bare", "paper.git"]);
    let client = agent(&app.socket, &app.root, true).await;
    let ask = async |tool: &str, args: Value| ok(&call(&client, tool, args).await);
    let main = || std::fs::read_to_string(app.root.join("main.tex")).unwrap();
    // Commits `text` as main.tex of a project.
    let commit = async |project: &str, text: &str| {
        let file = json!({ "project": project, "path": "main.tex", "text": text });
        ask("write_file", file).await;
        let paths = json!({ "project": project, "paths": ["main.tex"] });
        ask("git_stage", paths).await;
        let message = json!({ "project": project, "message": "Change it" });
        ask("git_commit", message).await
    };

    let none = ask("git_status", json!({})).await;
    assert!(none.contains("isn't in a Git repository"), "{none}");
    let made = ask("git_init", json!({})).await;
    assert_eq!(
        made,
        "On the branch main.\n2 files changed:\n- main.tex: untracked not staged\n- refs.bib: untracked not staged"
    );
    let staged = ask("git_stage", json!({ "paths": ["main.tex", "refs.bib"] })).await;
    assert!(staged.contains("- main.tex: added staged"), "{staged}");
    let back = json!({ "paths": ["refs.bib"], "unstage": true });
    let unstaged = ask("git_stage", back).await;
    assert!(unstaged.contains("- refs.bib: untracked"), "{unstaged}");
    ask("git_stage", json!({ "paths": ["refs.bib"] })).await;
    let committed = ask("git_commit", json!({ "message": "First" })).await;
    assert!(committed.starts_with("Committed as "), "{committed}");
    let url = remote.to_str().unwrap();
    git(&app.root, &config, &["remote", "add", "origin", url]);
    ask("git_push", json!({})).await;

    let cloned = ask("clone_project", json!({ "url": url, "name": "Copy" })).await;
    assert!(cloned.starts_with("Made and opened “Copy”"), "{cloned}");
    commit("Copy", &MAIN.replace("Intro", "Theirs")).await;
    ask("git_push", json!({ "project": "Copy" })).await;
    let pulled = ask("git_pull", json!({})).await;
    assert!(
        pulled.starts_with("On the branch main, 0 commits to push to origin/main and 0 commits to pull. Its remote is ")
            && pulled.ends_with("No files changed since the last commit."),
        "{pulled}"
    );
    assert_eq!(main(), MAIN.replace("Intro", "Theirs"));

    commit("Copy", &MAIN.replace("Intro", "Theirs again")).await;
    ask("git_push", json!({ "project": "Copy" })).await;
    commit("P", &MAIN.replace("Intro", "Ours")).await;
    let behind = refused(&call(&client, "git_push", json!({})).await);
    assert!(behind.contains("Pull first"), "{behind}");
    let conflicts = ask("git_pull", json!({})).await;
    assert!(
        conflicts.contains("A merge is under way") && conflicts.contains("- main.tex: conflicted"),
        "{conflicts}"
    );
    ask("git_abort_merge", json!({})).await;
    assert_eq!(main(), MAIN.replace("Intro", "Ours"));
    ask("git_pull", json!({})).await;
    commit("P", &MAIN.replace("Intro", "Both")).await;
    ask("git_push", json!({})).await;

    ask("write_file", json!({ "path": "main.tex", "text": MAIN })).await;
    let diff = ask("git_diff", json!({ "path": "main.tex" })).await;
    assert!(
        diff.contains("- \\section{Both}") && diff.contains("+ \\section{Intro}"),
        "{diff}"
    );
    let staged = json!({ "path": "main.tex", "staged": true });
    assert_eq!(
        ask("git_diff", staged).await,
        "Nothing is staged of main.tex."
    );
    let clean = ask("git_discard", json!({ "paths": ["main.tex"] })).await;
    assert!(
        clean.ends_with("No files changed since the last commit."),
        "{clean}"
    );
    assert_eq!(main(), MAIN.replace("Intro", "Both"));
    client.cancel().await.unwrap();
}
