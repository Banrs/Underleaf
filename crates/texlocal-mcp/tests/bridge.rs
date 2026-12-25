//! An agent's client reaching a project open in the app, through the `texlocal-mcp` helper as a client starts it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use rmcp::model::{CallToolRequestParams, CallToolResult, ProtocolVersion};
use rmcp::service::{ClientLifecycleMode, ClientServiceExt, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rmcp::{RoleClient, ServiceError};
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
    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.root.join(path), text).unwrap();
    }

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
        let folder = texlocal_mcp::folder(&state);
        let app = App {
            _dir: dir,
            agents,
            sessions,
            root,
            socket: folder.join(texlocal_mcp::SOCKET_FILE),
        };
        app.set_access(access).await;
        texlocal_mcp::start(Arc::clone(&app.sessions), folder);
        if access != "never" {
            wait_until("the app listens", || app.socket.exists());
        }
        app
    }

    async fn set_access(&self, access: &str) {
        let service = self.sessions.service();
        service
            .call("SetAgentAccess", json!({ "access": access }))
            .await
            .unwrap();
    }
}

struct Client(RunningService<RoleClient, ()>);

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
    Client(().serve_with_lifecycle(transport, lifecycle).await.unwrap())
}

/// The app with the project open and a client in its folder, which the person lets in.
async fn connected() -> (App, Client) {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    (app, client)
}

impl Client {
    async fn call(&self, tool: &str, args: Value) -> Result<CallToolResult, ServiceError> {
        let Value::Object(args) = args else { panic!() };
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(args);
        self.0.call_tool(params).await
    }

    /// Makes calls in turn, each with whether the tool "says" or "refuses", and what: `[…]` stands for any text.
    /// Gives the last one's structured answer.
    async fn converse(&self, calls: Value) -> Value {
        let calls: Vec<(String, Value, String, String)> = serde_json::from_value(calls).unwrap();
        let mut answer = Value::Null;
        for (tool, args, how, expected) in calls {
            let result = self.call(&tool, args).await.unwrap();
            let said = text(&result);
            let refused = result.is_error == Some(true);
            assert_eq!(
                if refused { "refuses" } else { "says" },
                how,
                "{tool}: {said}"
            );
            assert!(reads(&said, &expected), "{tool}: {said}\nisn't: {expected}");
            answer = result.structured_content.unwrap_or_default();
        }
        answer
    }

    async fn tools(&self) -> Vec<String> {
        let tools = self.0.list_all_tools().await.unwrap();
        tools.iter().map(|tool| tool.name.to_string()).collect()
    }
}

fn text(result: &CallToolResult) -> String {
    let text = result.content.iter().filter_map(|block| block.as_text());
    text.map(|text| text.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether a text is the one expected, where each `[…]` stands for any text.
fn reads(said: &str, expected: &str) -> bool {
    let Some((start, rest)) = expected.split_once("[…]") else {
        return said == expected;
    };
    let after = said.strip_prefix(start);
    let mut ends = after.into_iter().flat_map(|after| {
        let places = after.char_indices().map(|(at, _)| at);
        places.chain([after.len()]).map(|at| &after[at..])
    });
    ends.any(|after| reads(after, rest))
}

fn tools() -> Vec<Value> {
    let listed = texlocal_mcp::offline()["tools"]["tools"].take();
    let listed = listed.as_array().unwrap().iter();
    listed.map(|tool| tool["name"].clone()).collect()
}

async fn reads_the_project(modern: bool) {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let client = agent(&app.socket, &app.root, modern).await;
    assert_eq!(client.tools().await, tools());
    let info = client.0.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "texlocal");

    let read = client.converse(json!([
        ["project", {}, "says", "“P” at […]Main file main.tex, built with pdfLaTeX[…]"],
        ["projects", {}, "says", "[…]used when no project is named)[…]"],
        ["read_file", { "path": "main.tex", "from": 3, "to": 3 }, "says",
            "main.tex, lines 3–3 of 6:\n3\t\\section{Intro}\\label{intro}\nLines 4–6 follow: read on from line 4."],
    ]));
    assert_eq!(read.await["lines"], 6);
    let calls = client.converse(json!([
        ["labels", {}, "says", "1 label:\nintro (Intro): defined at main.tex:3; referred to at main.tex:4"],
        ["citations", { "key": "known" }, "says", "[…]defined at refs.bib:1; cited at main.tex:4[…]"],
        ["outline", {}, "says", "[…]\nIntro (Section, main.tex:3)"],
        ["search", { "query": "intro", "limit": 1 }, "says",
            "2 matches for “intro”:\nmain.tex:3:10: […]Showing 1–1 of 2; call again with offset 1 for the rest."],
        ["diagnostics", {}, "says", "Not built since the project opened.[…]"],
        // The project has no SyncTeX until it builds. A machine with TeX can answer this after compile.
        ["page_lines", { "page": 1 }, "refuses", "[…]"],
        ["pdf_location", { "file": "main.tex", "line": 3 }, "refuses", "No compiled PDF yet"],
        ["source_location", { "page": 1, "x": 10, "y": 10 }, "refuses", "No compiled PDF yet"],
        ["compile", { "wait_seconds": 120 }, "says", "The last build[…]"],
        ["stop_compile", {}, "says", "Stopped the build, if one was going."],
        ["outline", { "project": "Q" }, "refuses", "“Q” isn’t open in TeXLocal. Open now: “P”."],
    ]));
    calls.await;
    let bad = client.call("read_file", json!({})).await;
    assert!(
        bad.is_err(),
        "a call without its arguments is the client's mistake"
    );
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
    let (app, client) = connected().await;
    let tools = client.0.list_all_tools().await.unwrap();
    let annotated = |name: &str| {
        let tool = tools.iter().find(|tool| tool.name == name).unwrap();
        json!(tool.annotations)
    };
    assert_eq!(annotated("versions")["readOnlyHint"], true);
    let write = annotated("write_file");
    let hints = ["readOnlyHint", "destructiveHint", "idempotentHint"].map(|hint| &write[hint]);
    assert_eq!(hints, [false, true, true]);
    assert_eq!(annotated("add_reference")["openWorldHint"], true);
    assert_eq!(annotated("create_folder")["destructiveHint"], false);

    let written = client.converse(json!([
        ["write_file", { "path": "notes/todo.tex", "text": "first\nsecond\n" }, "says",
            "Wrote notes/todo.tex.\nVersion […] holds the files as they were; restore_version undoes this."],
    ]));
    let written = written.await;
    let version = written["snapshot"].as_str().unwrap();
    let edits = client.converse(json!([
        ["changes_pdf", { "version": version, "path": app.root.join("changes.txt") }, "refuses",
            "[…]changes.txt” isn’t a full path ending in .pdf."],
        ["read_file", { "path": "notes/todo.tex" }, "says",
            "notes/todo.tex, lines 1–2 of 2:\n1\tfirst\n2\tsecond"],
        ["project", {}, "says", "[…]Shown: main.tex[…]"],
        ["edit_file", { "path": "main.tex", "old_text": "{Intro}", "new_text": "{Introduction}" }, "says",
            "Replaced 1 place in main.tex.\nPart of this agent's current burst[…]"],
    ]));
    edits.await;
    let on_disk = app.read("main.tex");
    assert!(on_disk.contains("\\section{Introduction}"), "{on_disk}");
    let restored = format!("Put back main.tex as version {version} has them.\nVersion […]");
    let history = client.converse(json!([
        ["read_file", { "path": "main.tex", "from": 3, "to": 3 }, "says", "[…]\\section{Introduction}[…]"],
        ["edit_file", { "path": "main.tex", "old_text": "intro", "new_text": "start" }, "refuses",
            "The text to replace is in “main.tex” 2 times. Give more of the text around it, or replace them all."],
        ["compare_version", { "id": version, "path": "main.tex" }, "says",
            "[…]\n- \\section{Intro}\\label{intro}\n+ \\section{Introduction}\\label{intro}[…]"],
        ["versions", {}, "says", format!("[…]{version}: […]Before an Agent’s Edits[…]")],
        ["restore_version", { "id": version, "paths": ["main.tex"] }, "says", restored],
    ]));
    history.await;
    wait_until("main.tex is as it was", || app.read("main.tex") == MAIN);

    let shell = json!({ "engine": "xelatex", "shell_escape": true });
    let shell = client.call("settings", shell).await;
    assert!(shell.is_err(), "shell escape is no setting of an agent's");
    let calls = client.converse(json!([
        ["settings", { "engine": "xelatex" }, "says",
            "Changed. Main file main.tex, built with XeLaTeX; shell escape off; stopping at the first error off."],
        ["settings", {}, "refuses", "[…]"],
        ["rename_symbol", { "kind": "label", "from": "intro", "to": "start" }, "says",
            "Renamed the label “intro” to “start” in main.tex (2 places).[…]"],
        ["replace_all", { "query": "absent", "replacement": "x" }, "says",
            "Nothing matches “absent”, so nothing changed."],
        ["save_version", { "name": "Draft" }, "says", "[…], “Draft”."],
        ["show", { "path": "refs.bib" }, "says", "TeXLocal shows refs.bib."],
        ["project", {}, "says", "[…]Shown: refs.bib[…]"],
        ["create_folder", { "path": "figures" }, "says", "Made the folder figures."],
        ["move", { "from": "notes/todo.tex", "to": "figures/todo.tex" }, "says",
            "Moved notes/todo.tex to figures/todo.tex.[…]"],
    ]));
    calls.await;
    assert!(app.root.join("figures/todo.tex").is_file());
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), app.root.join("away")).unwrap();
    let calls = client.converse(json!([
        // Nothing is made or moved out of the project through a link.
        ["move", { "from": "figures/todo.tex", "to": "away/todo.tex" }, "refuses",
            "“away/todo.tex” leads out of the project through a link, so it is out of an agent’s reach."],
        // Nor anything hidden.
        ["write_file", { "path": ".git/config", "text": "[core]\n" }, "refuses",
            "“.git/config” isn’t among the project’s files, so it is out of an agent’s reach."],
    ]));
    calls.await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_the_person_doesnt_allow_is_told_so() {
    let app = App::open("whileOpen", Some("dontAllow")).await;
    let client = agent(&app.socket, &app.root, false).await;
    let told = "TeXLocal didn’t allow this agent to use “P”.[…]";
    let calls = json!([["outline", {}, "refuses", told]]);
    client.converse(calls).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_app_is_closed_the_helper_lists_the_tools_and_says_to_open_it() {
    for modern in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("agents/mcp.sock");
        let client = agent(&socket, dir.path(), modern).await;
        assert_eq!(client.tools().await, tools());
        let calls = json!([["outline", {}, "refuses", texlocal_mcp::CLOSED]]);
        client.converse(calls).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_helper_reaches_the_app_once_it_lets_agents_in_and_loses_it_when_it_stops() {
    let app = App::open("never", Some("alwaysAllow")).await;
    assert!(!app.socket.exists());
    let client = agent(&app.socket, &app.root, false).await;
    let outline = |how, expected| client.converse(json!([["outline", {}, how, expected]]));
    outline("refuses", texlocal_mcp::CLOSED).await;

    app.set_access("always").await;
    let always = app.socket.with_file_name(texlocal_mcp::ALWAYS_FILE);
    wait_until("the app listens and lets agents start it", || {
        app.socket.exists() && always.is_file()
    });
    outline("says", "[…]Intro (Section, main.tex:3)").await;

    app.set_access("whileOpen").await;
    wait_until("agents may no longer start the app", || !always.exists());
    outline("says", "[…]").await;

    app.set_access("never").await;
    wait_until("the socket goes", || !app.socket.exists());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // A call the app took as it stopped ends in an error.
        let told = client.call("outline", json!({})).await;
        if told.as_ref().map(text).ok().as_deref() == Some(texlocal_mcp::CLOSED) {
            break;
        }
        assert!(Instant::now() < deadline, "{told:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_goes_while_the_app_asks_about_it_is_no_longer_connected() {
    let app = App::open("whileOpen", None).await;
    let client = agent(&app.socket, &app.root, false).await.0;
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
    let (app, client) = connected().await;
    let calls = client.converse(json!([
        ["projects", {}, "says",
            "Projects TeXLocal knows:\n- “P” at […](open now, used when no project is named)"],
        ["new_project", { "name": "Q", "template": "article" }, "says", "Made and opened “Q” at […]"],
    ]));
    calls.await;
    assert_eq!(app.sessions.open_projects().len(), 2);
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("paper.tex"), MAIN).unwrap();
    let (zip, link) = (
        folder.path().join("paper.zip"),
        folder.path().join("link.tex"),
    );
    std::fs::write(&zip, "PK").unwrap();
    std::os::unix::fs::symlink(&zip, &link).unwrap();
    let not_opened = "[…]which is for the person using TeXLocal to do.";
    let calls = client.converse(json!([
        ["open_project", { "project": "Q" }, "says", "“Q” is open in TeXLocal already."],
        ["open_project", { "project": "Nope" }, "refuses",
            "No project in TeXLocal's library is named “Nope”.[…]"],
        ["open_project", { "project": zip }, "refuses", not_opened],
        ["open_project", { "project": link }, "refuses", not_opened],
    ]));
    calls.await;
    assert_eq!(app.sessions.open_projects().len(), 2);
    let calls = client.converse(json!([
        ["open_project", { "project": folder.path() }, "says", "Opened “[…]"],
        ["projects", {}, "says", "[…](opened where it is, open now)[…]"],
        // A tool still works on the project the agent's folder is in.
        ["outline", {}, "says", "[…]Intro (Section, main.tex:3)"],
        ["outline", { "project": "Q" }, "says", "[…]Introduction[…]"],
    ]));
    calls.await;
    assert_eq!(app.sessions.open_projects().len(), 3);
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
    let write =
        |project: Value| json!({ "project": project, "path": "notes.tex", "text": "draft" });
    let calls = client.converse(json!([
        ["open_project", { "project": other }, "says", "[…]"],
        ["write_file", write(json!("P")), "refuses", "[…]More than one project is named[…]"],
        ["write_file", write(json!(chapter)), "refuses", "[…]"],
    ]));
    calls.await;
    assert!(!other.join("notes.tex").exists());
    let calls = client.converse(json!([
        ["write_file", write(json!(other)), "says", "[…]"],
        ["read_file", { "path": "notes.tex" }, "says", "[…]draft"],
    ]));
    calls.await;
    assert!(!app.root.join("notes.tex").exists());

    // A nested project cannot open alongside its parent. Report the conflict without waiting for a window.
    std::fs::write(chapter.join("main.tex"), "Nested project").unwrap();
    let nested =
        json!([["open_project", { "project": chapter }, "refuses", "[…]Close “P” first[…]"]]);
    client.converse(nested).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_fixes_looks_up_and_imports_but_never_turns_shell_escape_on() {
    let (app, client) = connected().await;
    let from = tempfile::tempdir().unwrap();
    let file = |name: &str| from.path().join(name);
    let figure = file("plot.png");
    std::fs::write(&figure, "png").unwrap();
    std::fs::write(file("plot.bib"), "@book{knuth, title={TeX}}\n").unwrap();
    let calls = client.converse(json!([
        ["look_up", { "path": "main.tex", "line": 4, "column": 10 }, "says",
            "The label “intro”, defined at main.tex:3[…]"],
        ["apply_fix", { "id": "shellEscape" }, "refuses",
            "Shell escape lets a build run programs, so only the person using TeXLocal can turn it on."],
        ["apply_fix", { "id": "package:graphicx" }, "says", "Applied package:graphicx in main.tex.[…]"],
        ["import_files", { "paths": [figure], "folder": "figures" }, "says",
            "Copied figures/plot.png into the project."],
        ["import_files", { "paths": [figure], "folder": "figures", "conflict": null }, "refuses",
            "Nothing was copied: the project has plot.png already.[…]"],
        ["import_files", { "paths": [figure], "folder": "figures", "conflict": "keep_both" }, "says",
            "Copied figures/plot-2.png into the project.\nNamed apart from files already there: plot.png as \
             plot-2.png."],
    ]));
    calls.await;
    let plot = json!({ "path": "figures/plot-2.png" });
    let result = client.call("trash", plot).await.unwrap();
    let said = text(&result);
    let trashed = result.structured_content.unwrap()["trashed"].take();
    assert!(said.contains(trashed.as_str().unwrap()), "{said}");
    let calls = client.converse(json!([
        ["put_back", { "path": "figures/plot-2.png", "trashed": trashed }, "says",
            "Put figures/plot-2.png back from the Trash."],
        ["export_zip", { "dest": file("P.zip"), "for_arxiv": true }, "says", "[…]"],
        ["export_submission", { "path": file("sub.zip"), "anonymous": true }, "says",
            "[…]sub.zip, holding main.tex and refs.bib.[…]"],
        ["import_references", { "path": file("plot.bib") }, "says", "[…]keys: knuth.[…]"],
        ["page_image", { "page": 1 }, "refuses", "No compiled PDF yet"],
        ["reference_in_pdf", { "path": figure }, "refuses", "“plot.png” isn’t a PDF."],
        ["find_reference", { "query": " " }, "refuses", "Give some words of the title or the authors to find."],
        ["add_reference", { "id": " " }, "refuses", "“” isn’t a DOI or an arXiv identifier."],
    ]));
    calls.await;
    assert!(app.root.join("figures/plot-2.png").is_file());
    assert!(file("P.zip").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_tidies_the_bibliography_by_applying_a_fix_it_was_shown() {
    let app = App::open("whileOpen", Some("alwaysAllow")).await;
    let twice =
        "@article{notes, author={A. Lovelace}, year={1843}, title={Notes}, journal={Taylor}}\n";
    app.write("refs.bib", &format!("{REFS}{twice}"));
    let main = MAIN.replace("\\cite{known}", "\\cite{known} and \\cite{notes}");
    app.write("main.tex", &main);
    let client = agent(&app.socket, &app.root, false).await;
    let tidied = client.converse(json!([
        ["tidy_bibliography", {}, "says",
            "[…]refs.bib:2: “notes” is the same work as “known”, on line 1 of refs.bib. Fix \
             {\"type\":\"merge\",\"value\":{\"remove\":\"notes\",\"keep\":\"known\"}}: takes out “notes” and cites \
             “known” in its place.[…]"],
    ]));
    let tidied = tidied.await;
    let mut findings = tidied["findings"].as_array().unwrap().iter();
    let duplicate = findings.find(|f| f["kind"] == "duplicate").unwrap();
    let merged = client.converse(json!([
        ["apply_bibliography_fix", { "fix": duplicate["fix"] }, "says",
            "Took out “notes” and cited “known” in its place, in main.tex (1 place) and refs.bib (1 place).\n\
             Version […]"],
    ]));
    assert!(merged.await["snapshot"].is_string());
    let main = app.read("main.tex");
    assert!(main.contains("\\cite{known} and \\cite{known}"), "{main}");
    assert_eq!(app.read("refs.bib"), REFS);
    let versions = json!([["versions", {}, "says", "[…]Before an Agent’s Edits[…]"]]);
    client.converse(versions).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_comments_replies_and_resolves_with_a_version_before() {
    let (app, client) = connected().await;
    let comment = json!({ "path": "main.tex", "line": 4, "text": "Cite\nmore?", "reply": false });
    let added = "Added a comment above line 4 of main.tex.\nVersion […]";
    let calls = json!([["add_comment", comment, "says", added]]);
    client.converse(calls).await;
    let main = app.read("main.tex");
    let note = main.lines().nth(3).unwrap();
    assert!(reads(note, "% NOTE([…]): Cite more?"), "{main}");
    let author = &note["% NOTE(".len()..note.find(')').unwrap()];
    let listed = format!(
        "1 comment thread:\nmain.tex:4, about line 5: See \\ref{{intro}} and \\cite{{known}}.\n  NOTE {author}: Cite more?"
    );
    let listed = client.converse(json!([
        ["comments", {}, "says", listed],
        ["add_comment", { "path": "main.tex", "line": 4, "text": "Yes.", "reply": true }, "says",
            "Replied to the comment at main.tex:4.\nPart of this agent's current burst[…]"],
        ["comments", { "path": "main.tex" }, "says", "[…]"],
    ]));
    assert_eq!(listed.await["threads"][0]["entries"][1]["text"], "Yes.");
    let calls = client.converse(json!([
        ["resolve_comment", { "path": "main.tex", "line": 3 }, "refuses", "[…]has no comment at line 3[…]"],
        ["resolve_comment", { "path": "main.tex", "line": 5 }, "says", "[…]"],
        ["comments", {}, "says", "No comments."],
    ]));
    calls.await;
    assert_eq!(app.read("main.tex"), MAIN);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_a_comment_into_todo_notes_and_the_preamble_loads_the_package() {
    let (app, client) = connected().await;
    let calls = client.converse(json!([
        ["add_comment", { "path": "main.tex", "line": 4, "text": "Cite more?" }, "says", "[…]"],
        ["comment_as_todo", { "path": "main.tex", "line": 4 }, "says",
            "Turned the comment at main.tex:4 into todonotes notes and added \\usepackage{todonotes} to main.tex.\n\
             Part of this agent's current burst[…]"],
        ["comment_as_todo", { "path": "main.tex", "line": 4 }, "refuses", "[…]has no comment at line 4[…]"],
    ]));
    calls.await;
    let main = app.read("main.tex");
    let lines: Vec<&str> = main.lines().collect();
    assert_eq!(lines[1], "\\usepackage{todonotes}");
    let note = "\\todo[author={[…]]{Cite more?}%";
    assert!(reads(lines[4], note), "{main}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_sets_limits_and_reads_the_counts_against_them() {
    let (_app, client) = connected().await;
    let outline = client.converse(json!([
        ["settings", { "word_limit": 2, "page_limit": 10 }, "says",
            "Changed. Main file main.tex, built with pdfLaTeX; shell escape off; stopping at the first error off. \
             Limited to 2 words and 10 pages."],
        ["outline", {}, "says", "3 words, 1 over the limit of 2.\n[…]"],
    ]));
    let limit = json!({ "limit": 2, "over": 1 });
    assert_eq!(outline.await["wordLimit"], limit);
    let calls = client.converse(json!([
        ["project", {}, "says", "[…]\n3 words, 1 over the limit of 2.\n[…]"],
        ["settings", { "word_limit": 0 }, "says",
            "[…]stopping at the first error off. Limited to 10 pages."],
        ["outline", {}, "says", "3 words.\n[…]"],
    ]));
    calls.await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_tagging_on_and_reads_what_it_doesnt_cover() {
    let (app, client) = connected().await;
    let figure = json!({
        "path": "main.tex",
        "old_text": "\\begin{document}\n",
        "new_text": "\\usepackage{graphicx,caption}\n\\begin{document}\n\\includegraphics{plot}\n",
    });
    let calls = client.converse(json!([
        ["tagging", {}, "says",
            "Tagging is off: `set_tagging` turns it on in the main file.\n[…]\nEvery graphic has alternative text or \
             is marked as decoration."],
        ["edit_file", figure, "says", "[…]"],
        ["set_tagging", { "on": true }, "says",
            "Turned tagging on in main.tex: its \\DocumentMetadata, above \\documentclass, now has tagging=on.[…]"],
    ]));
    calls.await;
    let tagged = "\\DocumentMetadata{tagging=on}\n\\documentclass{article}\n";
    let main = app.read("main.tex");
    assert!(main.starts_with(tagged), "{main}");
    let report = client.converse(json!([
        ["tagging", {}, "says",
            "Tagging is on: the main file asks LaTeX to tag the PDF.\n1 package the document loads doesn’t work \
             with tagging, by TeXLocal’s copy of the LaTeX Project’s tagging-status list, read on 2026-12-10:\n  \
             caption (main.tex:3): not compatible yet; an update is expected\n[…]\n1 graphic has no alternative \
             text. Give each `alt={…}` in its options, or `artifact` if it is decoration:\n  main.tex:5: \
             \\includegraphics"],
    ]));
    let figures = json!([{ "kind": "image", "file": "main.tex", "line": 5 }]);
    assert_eq!(report.await["figures"], figures);
    let calls = client.converse(json!([
        ["set_tagging", { "on": true }, "says", "Tagging is on already, so nothing changed."],
        ["set_tagging", { "on": false }, "says",
            "Turned tagging off in main.tex, taking tagging=on out of its \\DocumentMetadata.[…]"],
    ]));
    calls.await;
    let main = app.read("main.tex");
    assert!(main.starts_with("\\documentclass{article}\n"), "{main}");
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
    let (app, client) = connected().await;
    let folder = tempfile::tempdir().unwrap();
    let notes = folder.path().join("Notes.html");
    let html =
        "<h1>Notes</h1><p>Some <em>text</em> and <img src=\"elsewhere.png\" alt=\"a plot\">.</p>";
    std::fs::write(&notes, html).unwrap();
    let imported = client.converse(json!([
        ["import_document", { "path": "Notes.html" }, "refuses", "“Notes.html” isn’t a full path."],
        ["import_document", { "path": notes }, "says",
            "Made and opened “Notes” at […]Left out of the conversion:\n- Images not stored in the document (1)\n\
             Read `main.tex` and compile to check the rest."],
    ]));
    let left_out = json!([{ "what": "Images not stored in the document", "count": 1 }]);
    assert_eq!(imported.await["leftOut"], left_out);
    assert_eq!(app.sessions.open_projects().len(), 2);

    let to = folder.path().join("P.docx");
    let exported = format!("Wrote the project to {} as a Word file.", to.display());
    let calls = client.converse(json!([
        ["export_docx", { "project": "P", "path": to }, "says", exported],
        ["export_docx", { "project": "P", "path": to }, "refuses", "[…]already exists"],
    ]));
    calls.await;
    assert!(std::fs::read(&to).unwrap().starts_with(b"PK"));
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
    let whole = json!({ "page": 1, "scale": 1 });
    if !renders {
        let calls = json!([["page_image", whole, "refuses", "[…]Poppler[…]"]]);
        client.converse(calls).await;
        return;
    }
    let page = client.call("page_image", whole).await.unwrap();
    assert_eq!(
        text(&page),
        "Page 1, 200 by 100 points, as a 200 by 100 pixel image, 1.00 pixels to a point."
    );
    let image = page.content.iter().find_map(|block| block.as_image());
    let image = image.expect("the page comes as an image");
    assert_eq!(image.mime_type, "image/png");
    assert!(image.data.starts_with("iVBORw0KGgo"), "a PNG");
    let structured = page.structured_content.unwrap();
    assert_eq!(structured["width"], 200);
    assert!(structured.get("png").is_none());
    let calls = client.converse(json!([
        ["page_image", { "page": 1, "x": 150, "y": 50 }, "says",
            "The region of page 1 at x 150.0, y 50.0, 50.0 wide and 50.0 high[…]"],
        ["clean", {}, "says", "[…]"],
    ]));
    calls.await;
    assert!(!app.root.join("build/main.pdf").exists());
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
    let titled = |title: &str| MAIN.replace("Intro", title);
    // Commits main.tex of a project with its section given a title.
    let commit = async |project: &str, title: &str| {
        let calls = client.converse(json!([
            ["write_file", { "project": project, "path": "main.tex", "text": titled(title) }, "says", "[…]"],
            ["git_stage", { "project": project, "paths": ["main.tex"] }, "says", "[…]"],
            ["git_commit", { "project": project, "message": "Change it" }, "says", "[…]"],
        ]));
        calls.await;
    };

    let calls = client.converse(json!([
        ["git_status", {}, "says", "[…]isn't in a Git repository[…]"],
        ["git_init", {}, "says",
            "On the branch main.\n2 files changed:\n- main.tex: untracked not staged\n- refs.bib: untracked not staged"],
        ["git_stage", { "paths": ["main.tex", "refs.bib"] }, "says", "[…]- main.tex: added staged[…]"],
        ["git_stage", { "paths": ["refs.bib"], "unstage": true }, "says", "[…]- refs.bib: untracked[…]"],
        ["git_stage", { "paths": ["refs.bib"] }, "says", "[…]"],
        ["git_commit", { "message": "First" }, "says", "Committed as […]"],
    ]));
    calls.await;
    let url = remote.to_str().unwrap();
    git(&app.root, &config, &["remote", "add", "origin", url]);
    let calls = client.converse(json!([
        ["git_push", {}, "says", "[…]"],
        ["clone_project", { "url": url, "name": "Copy" }, "says", "Made and opened “Copy”[…]"],
    ]));
    calls.await;
    commit("Copy", "Theirs").await;
    let calls = client.converse(json!([
        ["git_push", { "project": "Copy" }, "says", "[…]"],
        ["git_pull", {}, "says",
            "On the branch main, 0 commits to push to origin/main and 0 commits to pull. Its remote is […]No files \
             changed since the last commit."],
    ]));
    calls.await;
    assert_eq!(app.read("main.tex"), titled("Theirs"));

    commit("Copy", "Theirs again").await;
    let pushed = json!([["git_push", { "project": "Copy" }, "says", "[…]"]]);
    client.converse(pushed).await;
    commit("P", "Ours").await;
    let calls = client.converse(json!([
        ["git_push", {}, "refuses", "[…]Pull first[…]"],
        [
            "git_pull",
            {},
            "says",
            "[…]A merge is under way[…]- main.tex: conflicted[…]"
        ],
        ["git_abort_merge", {}, "says", "[…]"],
    ]));
    calls.await;
    assert_eq!(app.read("main.tex"), titled("Ours"));
    let pulled = json!([["git_pull", {}, "says", "[…]"]]);
    client.converse(pulled).await;
    commit("P", "Both").await;
    let calls = client.converse(json!([
        ["git_push", {}, "says", "[…]"],
        ["write_file", { "path": "main.tex", "text": MAIN }, "says", "[…]"],
        ["git_diff", { "path": "main.tex" }, "says", "[…]- \\section{Both}[…]+ \\section{Intro}[…]"],
        ["git_diff", { "path": "main.tex", "staged": true }, "says", "Nothing is staged of main.tex."],
        ["git_discard", { "paths": ["main.tex"] }, "says", "[…]No files changed since the last commit."],
    ]));
    calls.await;
    assert_eq!(app.read("main.tex"), titled("Both"));
}
