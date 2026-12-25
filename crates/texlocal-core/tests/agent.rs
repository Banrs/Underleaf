mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Asks, Rig, SESSION, names, write};
use serde_json::{Value, json};
use texlocal_core::agents::{self, AgentActivity};
use texlocal_core::{CoreError, ErrorKind};
use tokio::task::JoinHandle;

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

fn project() -> Rig {
    Rig::open(&[("main.tex", MAIN), ("ch.tex", CHAPTER), ("refs.bib", REFS)])
}

/// The project once its files are scanned, which the labels, citations and headings are read from.
fn scanned(files: &[(&str, &str)]) -> Rig {
    let rig = Rig::open(files);
    rig.section("outline", |outline| !outline.is_null());
    rig
}

/// A link in the project to an empty folder outside it, which it answers.
fn linked_outside(rig: &Rig) -> PathBuf {
    let outside = rig.library.path("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, rig.root().join("linked")).unwrap();
    outside
}

/// How many versions were kept for an agent.
fn agent_versions(rig: &Rig) -> usize {
    let reasons = rig.reasons().into_iter();
    reasons.filter(|reason| reason == "agent").count()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_question_is_answered_to_it_and_not_to_the_apps_listener() {
    let rig = project();
    rig.forget();
    let summary = rig.agent().call("ProjectSummary", json!({}));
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

    rig.agent()
        .refuses("CloseProject", json!({}), ErrorKind::Invalid);
    for command in [
        "AnswerAgent",
        "SetAgentAccess",
        "ForgetAgentGrants",
        "CheckForUpdate",
    ] {
        let refused = rig.agent().refusal(command, json!({}));
        assert_eq!(refused.id(), "unknown_command");
    }
    let gone = rig.sessions.ask(SESSION + 1, "ProjectSummary", json!({}));
    assert_eq!(gone.await.unwrap_err().kind, ErrorKind::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_read_as_the_editor_has_it_with_its_unsaved_edits() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% unsaved\n", None, false);
    let line = json!({ "path": "ch.tex", "from": 1, "to": 1 });
    let read = rig.agent().call("ReadText", line);
    assert_eq!(read["text"], "% unsaved\n");
    assert_eq!(read["lines"], 3);
    assert_eq!(read["unsaved"], true);
    let read = rig.agent().call("ReadText", json!({ "path": "refs.bib" }));
    assert_eq!(read["text"], REFS);
    assert_eq!(read["unsaved"], false);
    let outside = rig.library.path("outside.txt");
    fs::write(&outside, "secret").unwrap();
    symlink(&outside, rig.root().join("link.txt")).unwrap();
    fs::write(rig.root().join("figure.png"), [0x89, b'P', b'N', b'G']).unwrap();
    for (path, kind) in [
        ("nope.tex", ErrorKind::NotFound),
        ("../x.tex", ErrorKind::Invalid),
        ("link.txt", ErrorKind::Invalid),
        ("figure.png", ErrorKind::Invalid),
    ] {
        rig.agent()
            .refuses("ReadText", json!({ "path": path }), kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_citations_headings_and_checks_come_from_the_projects_scan() {
    let rig = scanned(&[("main.tex", MAIN), ("ch.tex", CHAPTER), ("refs.bib", REFS)]);
    let agent = rig.agent();
    let labels = agent.call("LabelIndex", json!({}));
    assert_eq!(names(&labels, "name"), ["ch", "intro", "nowhere"]);
    let intro = &agent.call("LabelIndex", json!({ "name": "intro" }))[0];
    let place = json!([{ "file": "main.tex", "line": 3 }]);
    assert_eq!(intro["defined"], place);
    assert_eq!(intro["used"].as_array().unwrap().len(), 2);

    let known = &agent.call("CitationIndex", json!({ "key": "known" }))[0];
    let place = json!([{ "file": "refs.bib", "line": 1 }]);
    assert_eq!(known["defined"], place);
    assert!(known["detail"].as_str().unwrap().contains("Notes"));

    let headings = agent.call("Headings", json!({}));
    let titles = &headings["headings"];
    assert_eq!(names(titles, "title"), ["Intro", "Chapter"]);
    assert_eq!(names(titles, "file"), ["main.tex", "ch.tex"]);
    assert_eq!([&titles[0]["line"], &titles[1]["line"]], [3, 1]);
    assert!(headings["words"].as_u64().unwrap() > 0);

    let issues = agent.call("Issues", json!({}));
    let nowhere = (issues["issues"].as_array().unwrap().iter())
        .find(|issue| issue["message"].as_str().unwrap().contains("nowhere"))
        .unwrap();
    assert_eq!(nowhere["from"], "check");
    assert_eq!(nowhere["file"], "main.tex");
    assert_eq!(nowhere["line"], 4);
    assert_eq!(issues["build"]["last"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_an_agent_asks_for_is_answered_when_it_ends_and_saves_the_edits_first() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% saved by the build\n", None, false);
    let built = rig.agent().call("BuildAndWait", json!({}));
    assert_eq!(built["build"]["compiling"], false);
    assert!(built["build"]["last"].is_object(), "{built}");
    assert!(rig.read("ch.tex").starts_with("% saved by the build\n"));
    let summary = rig.agent().call("ProjectSummary", json!({}));
    assert_eq!(summary["build"]["last"], built["build"]["last"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_right_after_a_file_was_written_isnt_outdated_by_that_write() {
    let rig = project();
    rig.agent().call("BuildAndWait", json!({}));
    let written = json!({ "path": "ch.tex", "text": "Written.\n" });
    rig.agent().call("WriteText", written);
    // The watcher has told of the write, and the session is still waiting for the disk to be quiet.
    std::thread::sleep(Duration::from_millis(100));
    let built = rig.agent().call("BuildAndWait", json!({}));
    assert_eq!(built["build"]["outdated"], false);
}

/// Waits until the library shows a connected agent that `matching` takes, and answers it.
#[track_caller]
fn connected(rig: &Rig, matching: impl Fn(&Value) -> bool) -> Value {
    let agents = |e: &Value| match e["value"]["type"].as_str() {
        Some("agents") => e["value"]["value"]["connected"].as_array().cloned(),
        _ => None,
    };
    let agent = |e: &Value| agents(e)?.into_iter().find(&matching);
    agent(&rig.find(|e| agent(e).is_some())).unwrap()
}

/// The question put to the person about a program, or about a folder it asks for.
#[track_caller]
fn question(rig: &Rig, about: impl AsRef<Path>) -> Value {
    let about = json!(about.as_ref());
    connected(rig, |agent| {
        agent["asking"] == true && (agent["program"] == about || agent["folder"] == about)
    })
}

fn set_access(rig: &Rig, access: &str) {
    let access = json!({ "access": access });
    rig.library.call("SetAgentAccess", access);
}

fn answer(rig: &Rig, question: &Value, answer: &str) {
    let answer = json!({ "id": question["id"], "answer": answer });
    rig.library.call("AnswerAgent", answer);
}

/// Has an agent ask for the project in `folder`, which it waits on.
fn asks_for(agent: &Arc<agents::Agent>, folder: &Path) -> JoinHandle<Result<(), CoreError>> {
    let (agent, folder) = (Arc::clone(agent), folder.to_owned());
    tokio::spawn(async move { agent.allowed(SESSION, "P", &folder).await })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_is_asked_about_once_per_folder_and_a_lasting_answer_is_kept() {
    let rig = project();
    let connect = |program: &str| Arc::new(rig.library.service.connect_agent(program));
    let root = rig.root();
    let refused = asks_for(&connect("claude"), &root).await.unwrap();
    assert_eq!(refused.unwrap_err().kind, ErrorKind::Denied);

    set_access(&rig, "whileOpen");
    let agent = connect("claude");
    let waiting = asks_for(&agent, &root);
    answer(&rig, &question(&rig, "claude"), "alwaysAllow");
    waiting.await.unwrap().unwrap();
    for (agent, folder) in [
        (&agent, root.join("ch")),
        (&connect("claude"), root.clone()),
    ] {
        asks_for(agent, &folder).await.unwrap().unwrap();
    }

    let stopped = asks_for(&connect("codex"), &root);
    question(&rig, "codex");
    set_access(&rig, "never");
    let later = asks_for(&agent, &root);
    for refused in [stopped, later] {
        let refused = refused.await.unwrap().unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Denied);
    }

    let settings = rig.library.app_settings();
    let access = settings.get("agentAccess");
    assert_eq!(access, None, "never is the default, so it isn't kept");
    let grant = json!({ "program": "claude", "folder": root, "until": null });
    assert_eq!(settings["agentGrants"], json!([grant]));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_for_a_day_lets_the_program_in_and_dont_allow_keeps_nothing() {
    let rig = project();
    set_access(&rig, "always");
    for (program, said) in [("codex", "dontAllow"), ("claude", "allowForADay")] {
        let agent = Arc::new(rig.library.service.connect_agent(program));
        let waiting = asks_for(&agent, &rig.root());
        answer(&rig, &question(&rig, program), said);
        assert_eq!(waiting.await.unwrap().is_ok(), said != "dontAllow");
    }
    let unknown = json!({ "id": 999, "answer": "dontAllow" });
    rig.library
        .refuses("AnswerAgent", unknown, ErrorKind::NotFound);
    let grants = rig.library.app_settings()["agentGrants"].take();
    assert_eq!(names(&grants, "program"), ["claude"]);
    assert!(grants[0]["until"].as_u64().is_some());
    rig.library.call("ForgetAgentGrants", json!({}));
    assert_eq!(rig.library.app_settings()["agentGrants"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_calls_show_what_it_is_doing_until_they_are_answered() {
    let rig = project();
    let agent = rig.library.service.connect_agent("claude");
    let shows = |activity: Value| {
        connected(&rig, |agent| {
            agent["program"] == "claude" && agent["activity"] == activity
        });
        rig.forget();
    };
    shows(Value::Null);
    let working = agent.calling(AgentActivity::Working);
    shows(json!("working"));
    let building = agent.calling(AgentActivity::Compiling);
    shows(json!("compiling"));
    let also = agent.calling(AgentActivity::Working);
    rig.listen(Duration::from_millis(200));
    assert!(!rig.heard("library"), "{:?}", rig.said());
    drop(building);
    shows(json!("working"));
    drop(also);
    rig.forget();
    drop(working);
    shows(Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_is_asked_about_one_folder_at_a_time_and_an_answer_is_for_the_one_shown() {
    let rig = project();
    set_access(&rig, "whileOpen");
    let agent = Arc::new(rig.library.service.connect_agent("claude"));
    let (shown, other) = (rig.root(), rig.library.path("secret"));
    let first = asks_for(&agent, &shown);
    let asked = question(&rig, &shown);
    let second = asks_for(&agent, &other);
    tokio::time::sleep(Duration::from_millis(100)).await;
    answer(&rig, &asked, "alwaysAllow");
    first.await.unwrap().unwrap();
    let asked = question(&rig, &other);
    assert_eq!(asked["session"], SESSION);
    answer(&rig, &asked, "dontAllow");
    let refused = second.await.unwrap().unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Denied);
    // Refused, it is no longer shown as on a project.
    rig.find(|e: &Value| {
        let agents = &e["value"]["value"];
        let agent = &agents["connected"][0];
        e["value"]["type"] == "agents"
            && agents["grants"] != json!([])
            && agent["asking"] == false
            && agent["project"].is_null()
    });
    let grant = json!({ "program": "claude", "folder": shown, "until": null });
    assert_eq!(rig.library.app_settings()["agentGrants"], json!([grant]));
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_question_cannot_grant_the_next_folder_on_the_connection() {
    let rig = project();
    set_access(&rig, "whileOpen");
    let agent = Arc::new(rig.library.service.connect_agent("codex"));
    let first = asks_for(&agent, &rig.root());
    let stale = question(&rig, rig.root());
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    let other = rig.library.path("other");
    let next = asks_for(&agent, &other);
    let current = question(&rig, &other);
    let stale = json!({ "id": stale["id"], "answer": "alwaysAllow" });
    rig.library
        .refuses("AnswerAgent", stale, ErrorKind::NotFound);
    answer(&rig, &current, "dontAllow");
    let refused = next.await.unwrap().unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Denied);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsaved_grant_never_allows_the_agent() {
    let rig = project();
    set_access(&rig, "whileOpen");
    let agent = Arc::new(rig.library.service.connect_agent("codex"));
    let waiting = asks_for(&agent, &rig.root());
    let asked = question(&rig, "codex");
    let settings = rig.library.path("state/.texlocal-app.json");
    fs::write(settings, "invalid settings").unwrap();
    let grant = json!({ "id": asked["id"], "answer": "alwaysAllow" });
    rig.library
        .refuses("AnswerAgent", grant, ErrorKind::Conflict);
    let refused = waiting.await.unwrap().unwrap_err();
    assert_eq!(refused.kind, ErrorKind::Denied);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_keeps_the_files_line_ending_and_never_rewrites_lossy_text() {
    let rig = project();
    let path = rig.root().join("ch.tex");
    let edit = json!({ "path": "ch.tex", "old": "one", "new": "a\nb", "all": false });
    for ending in ["\r", "\r\n", "\n"] {
        fs::write(&path, format!("one{ending}two")).unwrap();
        rig.agent().call("EditText", edit.clone());
        assert_eq!(rig.read("ch.tex"), format!("a{ending}b{ending}two"));
    }
    let bytes = b"one\n\xff\n";
    fs::write(&path, bytes).unwrap();
    rig.agent().refuses("EditText", edit, ErrorKind::Invalid);
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let written = json!({ "path": "ch.tex", "text": "new" });
    rig.agent()
        .refuses("WriteText", written.clone(), ErrorKind::Invalid);
    let big = 21 << 20;
    fs::File::create(&path).unwrap().set_len(big).unwrap();
    rig.agent()
        .refuses("WriteText", written, ErrorKind::Invalid);
    assert_eq!(path.metadata().unwrap().len(), big);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_writes_and_edits_files_with_a_version_before_its_first_edit() {
    let rig = project();
    let agent = rig.agent();
    let todo = json!({ "path": "notes/todo.tex", "text": "first\nsecond\n" });
    let written = agent.call("WriteText", todo);
    let expected = json!([{ "file": "notes/todo.tex", "count": 0 }]);
    assert_eq!(written["written"], expected);
    assert!(written["snapshot"].is_string(), "{written}");
    assert_eq!(rig.read("notes/todo.tex"), "first\nsecond\n");
    rig.section("tree", |tree| tree.to_string().contains("todo.tex"));
    let edit = |old: &str, new: &str, all| json!({ "path": "notes/todo.tex", "old": old, "new": new, "all": all });
    let edited = agent.call("EditText", edit("second", "2nd", false));
    let snapshot = &edited["snapshot"];
    assert!(snapshot.is_null(), "one version for a burst: {edited}");
    assert_eq!(rig.read("notes/todo.tex"), "first\n2nd\n");
    let absent = edit("absent", "x", false);
    agent.refuses("EditText", absent, ErrorKind::NotFound);
    let twice = edit("\n", "x", false);
    agent.refuses("EditText", twice, ErrorKind::Conflict);
    agent.call("EditText", edit("\n", " \n", true));
    assert_eq!(rig.read("notes/todo.tex"), "first \n2nd \n");
    assert_eq!(agent_versions(&rig), 1);

    let outside = linked_outside(&rig);
    for path in [
        "build/x.tex",
        ".texlocal.json",
        "../out.tex",
        "figure.png",
        "linked/x.tex",
    ] {
        let args = json!({ "path": path, "text": "x" });
        agent.refuses("WriteText", args, ErrorKind::Invalid);
    }
    assert!(!outside.join("x.tex").exists());
    // The agent's own writes aren't changes from outside.
    std::thread::sleep(Duration::from_secs(4));
    let reasons = rig.reasons();
    assert!(!reasons.contains(&json!("outside")), "{reasons:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_comments_replies_and_resolves_with_a_version_before_and_the_project_lists_threads()
 {
    let rig = project();
    let agent = rig.agent();
    let add = json!({ "path": "ch.tex", "line": 2, "text": "Which\nsection?", "author": "claude" });
    let added = agent.call("AgentAddComment", add);
    assert!(added["snapshot"].is_string(), "{added}");
    let note = rig.read("ch.tex").lines().nth(1).unwrap().to_owned();
    let date = note.strip_prefix("% NOTE(claude, ").unwrap();
    let date = date.strip_suffix("): Which section?").unwrap();
    assert!(date.len() == 10 && date.starts_with("20"), "{note}");

    let reply = json!({ "path": "ch.tex", "line": 2, "text": "The intro.", "author": "codex" });
    let replied = agent.call("AgentReplyComment", reply);
    assert!(replied["snapshot"].is_null(), "one burst");
    let listed = agent.call("Comments", json!({ "path": null }));
    assert_eq!(listed[0]["file"], "ch.tex");
    let thread = &listed[0]["threads"][0];
    assert_eq!(thread["line"], 2);
    assert_eq!(thread["anchor"], 4);
    assert_eq!(thread["about"], "Back to \\ref{intro}.");
    assert_eq!(thread["entries"][1]["author"], "codex");
    rig.section("comments", |files| {
        let entries = files[0]["threads"][0]["entries"].as_array();
        entries.is_some_and(|entries| entries.len() == 2)
    });
    let main = agent.call("Comments", json!({ "path": "main.tex" }));
    assert_eq!(main, json!([]));

    let resolve = |line| json!({ "path": "ch.tex", "line": line });
    for line in [1, 9] {
        agent.refuses("AgentResolveComment", resolve(line), ErrorKind::NotFound);
    }
    for (path, text) in [("ch.tex", " "), ("refs.bib", "x")] {
        let add = json!({ "path": path, "line": 1, "text": text, "author": "claude" });
        agent.refuses("AgentAddComment", add, ErrorKind::Invalid);
    }
    agent.call("AgentResolveComment", resolve(3));
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_a_comment_into_a_todo_note_and_the_main_file_loads_todonotes() {
    let rig = project();
    let doc = rig.open_document("ch.tex");
    doc.edit(0, 0, "% TODO: tighten\n", None, false);
    let comment = |path: &str| json!({ "path": path, "line": 1 });
    let turned = rig.agent().call("CommentAsTodo", comment("ch.tex"));
    assert_eq!(turned["addedTo"], "main.tex");
    assert_eq!(turned["needsPackage"], false);
    assert!(turned["edits"].is_null(), "{turned}");
    let mut written = names(&turned["written"], "file");
    written.sort();
    assert_eq!(written, ["ch.tex", "main.tex"]);
    assert!(turned["snapshot"].is_string(), "{turned}");
    assert_eq!(rig.read("ch.tex"), format!("\\todo{{tighten}}%\n{CHAPTER}"));
    let loads = MAIN.replace("{article}\n", "{article}\n\\usepackage{todonotes}\n");
    assert_eq!(rig.read("main.tex"), loads);
    assert_eq!(rig.reasons()[0], "agent");

    for (path, kind) in [
        ("ch.tex", ErrorKind::NotFound),
        (".hidden/ch.tex", ErrorKind::Invalid),
    ] {
        rig.agent().refuses("CommentAsTodo", comment(path), kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_replace_all_saves_a_version_only_when_something_matches() {
    let rig = project();
    let replace = |query: &str| json!({ "query": query, "replacement": "x", "matchCase": true, "wholeWord": false });
    let before = rig.reasons();
    let none = rig.agent().call("Replace", replace("absent"));
    let nothing = json!({ "edits": null, "written": [], "snapshot": null });
    assert_eq!(none, nothing);
    assert_eq!(rig.reasons(), before);
    let some = rig.agent().call("Replace", replace("Back"));
    assert!(some["snapshot"].is_string(), "{some}");
    assert_eq!(rig.read("ch.tex"), CHAPTER.replace("Back", "x"));
}

fn rename_label(rig: &Rig, from: &str, to: &str) -> Value {
    let rename = json!({ "kind": "label", "from": from, "to": to });
    rig.agent().call("RenameSymbol", rename)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_edit_of_the_shown_document_reaches_the_editor_as_an_undoable_reload() {
    let rig = project();
    let doc = rig.open_document("main.tex");
    doc.edit(0, 0, "% typed\n", None, false);
    let args = json!({ "path": "main.tex", "old": "Intro", "new": "Introduction", "all": false });
    rig.agent().call("EditText", args);
    let main = rig.read("main.tex");
    assert!(main.starts_with("% typed\n"), "saved first");
    assert!(main.contains("\\section{Introduction}"));
    // The app applies it as an edit, which the session takes as the disk's text.
    let reload = rig.event("reload", |edits| edits["path"] == "main.tex");
    assert_eq!(reload["agent"], true, "named as an agent's in the undo");
    common::apply(&doc, &reload["edits"][0]);
    let shown = doc.with(|source| source.text());
    assert!(shown.contains("\\section{Introduction}"));

    let renamed = rename_label(&rig, "intro", "start");
    let mut files = names(&renamed["written"], "file");
    files.sort();
    assert_eq!(files, ["ch.tex", "main.tex"]);
    assert!(rig.read("ch.tex").contains("\\ref{start}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_edit_before_the_editor_takes_the_first_keeps_both() {
    let rig = project();
    let _doc = rig.open_document("main.tex");
    let edit = |old: &str, new: &str| {
        let edit = json!({ "path": "main.tex", "old": old, "new": new, "all": false });
        rig.agent().call("EditText", edit)
    };
    edit("Intro", "Opening");
    // The reload hasn't been applied in the editor: the disk is newer and is what an agent reads and edits.
    edit("Opening}", "Start}\\label{new}");
    assert!(rig.read("main.tex").contains("\\section{Start}"));
    let line = json!({ "path": "main.tex", "from": 3, "to": 3 });
    let read = rig.agent().call("ReadText", line);
    assert!(read["text"].as_str().unwrap().contains("Start"), "{read}");
    rename_label(&rig, "new", "newer");
    // Made on disk in every file, the shown one too, so none is left half renamed.
    rename_label(&rig, "intro", "start");
    let labels = "\\section{Start}\\label{newer}\\label{start}";
    assert!(rig.read("main.tex").contains(labels));
    assert!(rig.read("ch.tex").contains("\\ref{start}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cant_touch_hidden_files_or_reach_out_of_the_project() {
    // Prepare the links before watching the project so the fixture itself is not an outside edit.
    let rig = Rig::open_with(&[("main.tex", MAIN), ("ch.tex", CHAPTER)], |library| {
        let root = library.project_root("P");
        let outside = library.path("outside");
        write(&root, &[(".git/config", "[core]\n")]);
        write(&outside, &[("secret.txt", "secret")]);
        symlink(&outside, root.join("linked")).unwrap();
    });
    let agent = rig.agent();
    let history = rig.call("SaveVersion", json!({ "name": "Draft" }));
    assert!(history["id"].is_string());
    for path in [
        ".git/config",
        ".claude/settings.json",
        ".texlocal-history/working.json",
        "a/.hidden/x.tex",
    ] {
        let write = json!({ "path": path, "text": "x" });
        agent.refuses("WriteText", write, ErrorKind::Invalid);
    }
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
        let refused = agent.refusal(command, args);
        assert_eq!(refused.id(), "invalid_command", "{command}");
    }
    rig.open_document("linked/secret.txt");
    let search = json!({ "query": "secret", "matchCase": true, "wholeWord": false });
    let found = agent.call("Search", search);
    assert_eq!(found, json!([]), "a search stays in the project too");
    for (from, to) in [
        (".git", "git"),
        ("main.tex", ".git/main.tex"),
        (".texlocal-history", "h"),
        ("linked/secret.txt", "got.txt"),
        ("ch.tex", "linked/ch.tex"),
    ] {
        let args = json!({ "from": from, "to": to });
        agent.refuses("AgentMove", args, ErrorKind::Invalid);
    }
    let compare = json!({ "id": history["id"], "path": "linked/secret.txt" });
    for (command, args) in [
        ("ReadText", json!({ "path": "linked/secret.txt" })),
        ("CompareVersion", compare),
        ("Trash", json!({ "path": ".git" })),
        ("Trash", json!({ "path": "linked/secret.txt" })),
        ("AgentCreateFolder", json!({ "path": "linked/new" })),
    ] {
        agent.refuses(command, args, ErrorKind::Invalid);
    }
    assert!(rig.library.path("outside/secret.txt").exists());
    assert_eq!(rig.read(".git/config"), "[core]\n");
    let into = json!({ "from": "ch.tex", "to": "chapters/ch.tex" });
    assert_eq!(agent.call("AgentMove", into)["to"], "chapters/ch.tex");
    let made = agent.call("AgentCreateFolder", json!({ "path": "figures" }));
    assert_eq!(made, "figures");
    assert_eq!(rig.versions()[0]["name"], "Draft");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_from_outside_next_to_an_agents_edit_still_gets_its_versions() {
    let rig = project();
    // Answered after the history has recorded the project as opened.
    rig.versions();
    write(&rig.root(), &[("refs.bib", "@misc{theirs}\n")]);
    let mine = json!({ "path": "notes.tex", "text": "mine\n" });
    rig.agent().call("WriteText", mine);
    common::wait_until("a version of the change from outside", || {
        rig.reasons().contains(&json!("outside"))
    });
    let reasons = rig.reasons();
    assert!(reasons.contains(&json!("agent")), "{reasons:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_applies_a_builds_fixes_but_never_turns_shell_escape_on() {
    let rig = project();
    let agent = rig.agent();
    let settings = || agent.call("ProjectSummary", json!({}))["settings"].take();
    for (command, args) in [
        ("AgentApplyFix", json!({ "id": "shellEscape" })),
        ("ApplyFix", json!({ "id": "shellEscape" })),
        ("SetSettings", json!({ "patch": { "shellEscape": true } })),
        ("AgentApplyFix", json!({ "id": "run:rm" })),
    ] {
        agent.refuses(command, args, ErrorKind::Invalid);
    }
    assert_eq!(settings()["shellEscape"], false);

    let added = agent.call("AgentApplyFix", json!({ "id": "package:graphicx" }));
    assert_eq!(added["edits"]["written"][0]["file"], "main.tex");
    assert!(added["edits"]["snapshot"].is_string(), "{added}");
    assert!(rig.read("main.tex").contains("\\usepackage{graphicx}"));
    let engine = agent.call("AgentApplyFix", json!({ "id": "engine:xelatex" }));
    assert_eq!(engine["edits"], Value::Null);
    assert_eq!(settings()["engine"], "xelatex");
    assert_eq!(settings()["shellEscape"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_imports_files_into_folders_it_may_write_and_is_told_of_a_clash() {
    let rig = project();
    let from = rig.library.path("from");
    let files = [
        ("plot.png", "png"),
        ("data/a.csv", "1,2\n"),
        ("hidden/.env", "x"),
    ];
    write(&from, &files);
    let import = |folder: &str, paths: &[&str], conflict: Value| {
        let paths: Vec<_> = paths.iter().map(|path| from.join(path)).collect();
        let args = json!({ "folder": folder, "paths": paths, "conflict": conflict });
        rig.agent().ask("AgentImportFiles", args)
    };
    let made = import("figures", &["plot.png", "data"], Value::Null).unwrap();
    let paths = json!(["figures/plot.png", "figures/data/a.csv"]);
    assert_eq!(made["paths"], paths);
    assert_eq!(rig.read("figures/data/a.csv"), "1,2\n");

    let again = |conflict: Value| import("figures", &["plot.png"], conflict).unwrap();
    let clash = again(Value::Null);
    assert_eq!(clash["paths"], json!([]));
    assert_eq!(clash["existing"][0]["path"], "plot.png");
    let both = again(json!("keepBoth"));
    assert_eq!(both["paths"], json!(["figures/plot-2.png"]));
    fs::write(from.join("plot.png"), "newer").unwrap();
    let replaced = again(json!("replace"));
    assert_eq!(replaced["paths"], json!(["figures/plot.png"]));
    assert_eq!(rig.read("figures/plot.png"), "newer");

    let outside = linked_outside(&rig);
    for (folder, path) in [
        (".git", "plot.png"),
        ("build", "plot.png"),
        ("linked", "plot.png"),
        ("figures/plot.png", "plot.png"),
        ("", "hidden"),
    ] {
        let refused = import(folder, &[path], Value::Null).unwrap_err();
        assert_eq!(refused.kind, ErrorKind::Invalid, "{folder}");
    }
    let relative = json!({ "folder": "", "paths": ["plot.png"] });
    rig.agent()
        .refuses("AgentImportFiles", relative, ErrorKind::Invalid);
    assert!(!rig.root().join("hidden").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_puts_back_only_what_is_in_the_trash_and_only_where_it_may_write() {
    let rig = project();
    let agent = rig.agent();
    let trashed = agent.call("Trash", json!({ "path": "ch.tex" }));
    let _trashed = common::Trashed(trashed.as_str().unwrap().into());
    assert!(!rig.root().join("ch.tex").exists());

    let elsewhere = rig.library.path("elsewhere.tex");
    fs::write(&elsewhere, "mine").unwrap();
    let taken = json!({ "path": "taken.tex", "trashed": elsewhere });
    agent.refuses("PutBack", taken, ErrorKind::Invalid);
    assert!(elsewhere.exists() && !rig.root().join("taken.tex").exists());
    let hidden = json!({ "path": ".git/ch.tex", "trashed": trashed });
    agent.refuses("PutBack", hidden, ErrorKind::Invalid);

    let back = json!({ "path": "ch.tex", "trashed": trashed });
    agent.call("PutBack", back);
    assert_eq!(rig.read("ch.tex"), CHAPTER);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_exports_a_zip_only_to_a_new_file() {
    let rig = project();
    let agent = rig.agent();
    let dest = rig.library.path("out.zip");
    let export = |dest: &Path| json!({ "dest": dest, "forArxiv": false });
    agent.call("ExportZip", export(&dest));
    assert!(dest.is_file());
    fs::write(&dest, "theirs").unwrap();
    agent.refuses("ExportZip", export(&dest), ErrorKind::Conflict);
    let copy = json!({ "dest": dest, "anonymous": false });
    agent.refuses("ExportSubmission", copy, ErrorKind::Conflict);
    assert_eq!(fs::read_to_string(&dest).unwrap(), "theirs");
    fs::create_dir(rig.root().join(".git")).unwrap();
    for dest in [
        "out.zip".into(),
        rig.library.path("out.tar"),
        rig.root().join(".git/out.zip"),
    ] {
        agent.refuses("ExportZip", export(&dest), ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_pdf_of_what_changed_goes_only_to_a_new_pdf_from_a_version_there_is() {
    let rig = project();
    for (from, to) in [
        ("1", rig.library.path("changes.zip")),
        ("1", "changes.pdf".into()),
        ("not a version", rig.library.path("changes.pdf")),
    ] {
        let changes = json!({ "from": from, "to": to });
        rig.agent()
            .refuses("ChangesPdf", changes, ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_looks_up_a_place_in_a_file_open_or_not() {
    let rig = scanned(&[("main.tex", MAIN), ("ch.tex", CHAPTER), ("refs.bib", REFS)]);
    let look = |path: &str, line: u32, column: u32| json!({ "path": path, "line": line, "column": column });
    // ch.tex isn't open: "Back to \ref{intro}." has the label from column 14.
    let found = rig.agent().call("AgentLookUp", look("ch.tex", 2, 14));
    assert_eq!(found["kind"], "label");
    assert_eq!(found["title"], "intro");
    assert_eq!(found["place"]["file"], "main.tex");
    assert_eq!(found["place"]["line"], 3);
    let open = rig.agent().call("AgentLookUp", look("main.tex", 4, 11));
    assert_eq!(open["title"], "intro");
    let nothing = rig.agent().call("AgentLookUp", look("main.tex", 2, 1));
    assert_eq!(nothing, Value::Null);
    let past = look("main.tex", 1, 99);
    rig.agent().refuses("AgentLookUp", past, ErrorKind::Invalid);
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
    let page = json!({ "page": 1 });
    let unbuilt = project();
    unbuilt
        .agent()
        .refuses("PageImage", page.clone(), ErrorKind::NotFound);
    drop(unbuilt);

    let rig = Rig::open(&[("main.tex", MAIN), ("build/main.pdf", &box_pdf())]);
    let agent = rig.agent();
    // A Mac renders with CoreGraphics; elsewhere Poppler does, when it is installed.
    if !cfg!(target_os = "macos") && !(on_path("pdftoppm") && on_path("pdfinfo")) {
        let refused = agent.refusal("PageImage", page);
        assert!(refused.text().contains("Poppler"));
        return;
    }
    let whole = agent.call("PageImage", json!({ "page": 1, "scale": 1.0 }));
    assert_eq!(whole["pageWidth"], 200.0);
    assert_eq!(whole["pageHeight"], 100.0);
    assert_eq!(png_size(whole["png"].as_str().unwrap()), (200, 100));
    let region = json!({ "x": 10.0, "y": 60.0, "width": 50.0, "height": 30.0 });
    let boxed = json!({ "page": 1, "region": region, "scale": 2.0 });
    let boxed = agent.call("PageImage", boxed);
    assert_eq!(boxed["width"], 100);
    assert_eq!(boxed["height"], 60);
    assert_eq!(png_size(boxed["png"].as_str().unwrap()), (100, 60));
    assert_eq!(agent.call("PageImage", page)["width"], 1200);
    agent.refuses("PageImage", json!({ "page": 2 }), ErrorKind::Invalid);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_papers_pdf_anywhere_gives_its_doi_and_title() {
    let rig = project();
    let agent = rig.agent();
    let paper = rig.library.path("handbook.pdf");
    let text = "BT /F1 8 Tf 10 50 Td (The DOI Handbook, doi:10.1000/182.) Tj ET\n";
    fs::write(&paper, pdf(text, "The DOI Handbook")).unwrap();
    let asked = json!({ "path": paper });
    // A Mac reads it with PDFKit; elsewhere Poppler does, when it is installed.
    if !cfg!(target_os = "macos") && !(on_path("pdftotext") && on_path("pdfinfo")) {
        let refused = agent.refusal("ReferenceInPdf", asked);
        assert!(refused.text().contains("Poppler"));
        return;
    }
    let found = agent.call("ReferenceInPdf", asked);
    let expected = json!({ "id": "10.1000/182", "title": "The DOI Handbook" });
    assert_eq!(found, expected);
    let notes = rig.library.path("notes.pdf");
    fs::write(&notes, "not a PDF").unwrap();
    for path in [notes, "handbook.pdf".into()] {
        let asked = json!({ "path": path });
        agent.refuses("ReferenceInPdf", asked, ErrorKind::Invalid);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_cant_read_the_persons_zotero_library() {
    let rig = project();
    for (command, asked) in [
        ("FindInZotero", json!({ "query": "waves" })),
        ("AddReference", json!({ "id": "zotero:X42A7DEE" })),
    ] {
        let refused = rig.agent().refusal(command, asked);
        assert_eq!(refused.id(), "zotero_not_for_agents", "{command}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_merges_a_duplicate_tidying_found_and_its_citations_name_the_entry_kept() {
    let twice = "@article{notes, author={A. Lovelace}, year={1843}, title={Notes}}\n";
    let refs = format!("{REFS}\n{twice}");
    let main = MAIN.replace("\\cite{known}", "\\cite{known,notes}");
    let rig = scanned(&[
        ("main.tex", &main),
        ("ch.tex", CHAPTER),
        ("refs.bib", &refs),
    ]);
    let agent = rig.agent();
    let found = agent.call("TidyBibliography", json!({}));
    let mut findings = found.as_array().unwrap().iter();
    let duplicate = findings.find(|finding| finding["kind"] == "duplicate");
    let duplicate = duplicate.unwrap_or_else(|| panic!("{found}"));
    assert_eq!(duplicate["key"], "notes");
    assert_eq!(duplicate["line"], 3);
    let merge = json!({ "type": "merge", "value": { "remove": "notes", "keep": "known" } });
    assert_eq!(duplicate["fix"], merge);
    assert_eq!(rig.read("refs.bib"), refs, "tidying only proposes");

    let merge = json!({ "fix": merge });
    let merged = agent.call("ApplyTidyFix", merge.clone());
    assert!(merged["snapshot"].is_string(), "{merged}");
    assert_eq!(rig.read("refs.bib"), REFS);
    assert!(rig.read("main.tex").contains("\\cite{known,known}"));
    assert_eq!(agent_versions(&rig), 1);
    agent.refuses("ApplyTidyFix", merge, ErrorKind::Conflict);

    let rename = json!({ "type": "rename", "value": { "from": "known", "to": "lovelace1843" } });
    agent.call("ApplyTidyFix", json!({ "fix": rename }));
    assert!(rig.read("refs.bib").starts_with("@article{lovelace1843,"));
    let cites = "\\cite{lovelace1843,lovelace1843}";
    assert!(rig.read("main.tex").contains(cites));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_imports_a_library_skipping_what_the_bibliography_has_and_freeing_clashing_keys() {
    let rig = scanned(&[("main.tex", MAIN), ("ch.tex", CHAPTER), ("refs.bib", REFS)]);
    let agent = rig.agent();
    let library = rig.library.path("Exported Items.bib");
    let items = "@book{lovelace, author={Lovelace, Ada}, year={1843}, title={{Notes}}}\n\
         @book{known, author={Alan Turing}, year={1936}, title={Computable Numbers}}\n\
         @misc{knuth1984, author={Donald Knuth}, year={1984}, title={Literate Programming}}\n";
    fs::write(&library, items).unwrap();
    let imported = agent.call("ImportReferences", json!({ "path": library }));
    assert_eq!(imported["file"], "refs.bib");
    assert_eq!(imported["added"], json!(["knowna", "knuth1984"]));
    let renamed = json!([{ "from": "known", "to": "knowna" }]);
    assert_eq!(imported["renamed"], renamed);
    let skipped = json!([{ "key": "lovelace", "inBibliography": "known" }]);
    assert_eq!(imported["skipped"], skipped);
    assert!(imported["edits"]["snapshot"].is_string(), "{imported}");
    let refs = rig.read("refs.bib");
    assert!(refs.starts_with(REFS), "{refs}");
    let turing = "\n@book{knowna, author={Alan Turing}";
    assert!(refs.contains(turing), "{refs}");

    let again = agent.call("ImportReferences", json!({ "path": library }));
    assert_eq!(again["added"], json!([]));
    assert_eq!(again["edits"], Value::Null);
    assert_eq!(rig.read("refs.bib"), refs);

    let unknown = rig.library.path("library.txt");
    fs::write(&unknown, "text").unwrap();
    for (path, kind) in [
        (unknown, ErrorKind::Invalid),
        ("refs.bib".into(), ErrorKind::Invalid),
        (rig.library.path("missing.bib"), ErrorKind::NotFound),
    ] {
        agent.refuses("ImportReferences", json!({ "path": path }), kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ris_library_is_read_through_pandoc_keeping_its_dois() {
    let rig = project();
    let library = rig.library.path("export.ris");
    let ris = "TY  - JOUR\nAU  - Knuth, Donald E.\nTI  - Literate Programming\nT2  - The Computer Journal\n\
               PY  - 1984\nDO  - 10.1093/comjnl/27.2.97\nER  - \n";
    fs::write(&library, ris).unwrap();
    let asked = json!({ "path": library });
    if !common::pandoc() {
        rig.agent()
            .refuses("ImportReferences", asked, ErrorKind::NotFound);
        return;
    }
    let imported = rig.agent().call("ImportReferences", asked);
    assert_eq!(imported["added"], json!(["knuth1984literate"]));
    let refs = rig.read("refs.bib");
    assert!(refs.contains("doi = {10.1093/comjnl/27.2.97}"), "{refs}");
    assert!(refs.contains("journal = {The Computer Journal}"), "{refs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_turns_tagging_on_in_the_main_file_on_disk_with_a_version_before() {
    let rig = project();
    let agent = rig.agent();
    rig.open_document("main.tex");
    let report = agent.call("TaggingReport", json!({}));
    assert_eq!(report["tagging"], "off");
    let on = agent.call("SetTagging", json!({ "on": true }));
    assert_eq!(on["edits"], Value::Null);
    assert_eq!(on["written"], json!([{ "file": "main.tex", "count": 1 }]));
    let tagged = format!("\\DocumentMetadata{{tagging=on}}\n{MAIN}");
    assert_eq!(rig.read("main.tex"), tagged);
    assert_eq!(agent.reasons()[0], "agent");
    let again = agent.call("SetTagging", json!({ "on": true }));
    assert_eq!(again["written"], json!([]));
    agent.call("SetTagging", json!({ "on": false }));
    assert_eq!(rig.read("main.tex"), MAIN);
}
