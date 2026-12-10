//! An agent's client reaching a project open in the app, through the `texlocal-mcp` helper as a client starts it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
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

/// Answers each question the app asks about an agent as the person at the Mac would, or leaves it unanswered given no
/// answer, keeping the agents the app last published.
fn answer_agents(
    service: Arc<Service>,
    said: Receiver<String>,
    answer: Option<&'static str>,
    agents: Arc<Mutex<Value>>,
) {
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        for said in said {
            let said: Value = serde_json::from_str(&said).unwrap();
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
        let (tx, said) = channel();
        let tx = std::sync::Mutex::new(tx);
        let listener = Box::new(move |said: String| drop(tx.lock().unwrap().send(said)));
        let sessions = Arc::new(Sessions::new(Arc::clone(&service), listener));
        let agents = Arc::default();
        answer_agents(Arc::clone(&service), said, answer, Arc::clone(&agents));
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
            cmd.env("TEXLOCAL_MCP_SOCKET", socket)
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

const TOOLS: [&str; 12] = [
    "projects",
    "project",
    "read_file",
    "compile",
    "diagnostics",
    "search",
    "labels",
    "citations",
    "outline",
    "pdf_location",
    "source_location",
    "page_lines",
];

async fn reads_the_project(modern: bool) {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, modern).await;
    assert_eq!(names(&client.list_all_tools().await.unwrap()), TOOLS);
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
        listed.contains("(used when no project is named)"),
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

    let built = call(&client, "compile", json!({ "wait_seconds": 120 })).await;
    let built = ok(&built);
    assert!(built.starts_with("The last build"), "{built}");
    refused(&call(&client, "page_lines", json!({ "page": 1 })).await);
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
    assert_eq!(names(&client.list_all_tools().await.unwrap()), TOOLS);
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
    wait_until("the app listens", || app.socket.exists());
    let always = app.socket.with_file_name(texlocal_mcp::ALWAYS_FILE);
    assert!(always.exists());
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
