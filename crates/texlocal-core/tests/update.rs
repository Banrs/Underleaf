mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::Library;
use serde_json::{Value, json};
use texlocal_core::ErrorKind;
use texlocal_core::service::Service;
use texlocal_core::session::Sessions;

const RUNNING: &str = env!("CARGO_PKG_VERSION");
const PATIENCE: Duration = Duration::from_secs(120);

/// A server on a free port of the loopback standing in for GitHub's API. It answers every request alike and keeps
/// the head of each.
struct GitHub {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl GitHub {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn github(status: u16, body: impl ToString) -> GitHub {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (heads, body) = (Arc::clone(&asked), body.to_string());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            let mut read = [0; 4096];
            while !request.contains("\r\n\r\n") {
                let n = stream.read(&mut read).unwrap();
                assert!(n > 0, "{request}");
                request.push_str(std::str::from_utf8(&read[..n]).unwrap());
            }
            heads.lock().unwrap().push(request);
            let head = format!(
                "HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all((head + &body).as_bytes()).unwrap();
        }
    });
    GitHub { port, asked }
}

/// The latest release as GitHub's API gives one, with a URL of its own that isn't this repository's.
fn release(tag: &str) -> Value {
    json!({
        "tag_name": tag,
        "name": "TeXLocal, newer",
        "body": "- A grid for tables\r\n- Git",
        "draft": false,
        "prerelease": false,
        "html_url": format!("https://example.com/releases/{tag}"),
        "assets": [{ "name": "TeXLocal.zip", "browser_download_url": "https://example.com/TeXLocal.zip" }],
    })
}

/// A library that asks `github` in GitHub's place.
fn asking(github: &GitHub) -> Library {
    let library = Library::new();
    library.service.ask_for_updates_at(github.port);
    library
}

async fn set_checks(library: &Library, on: bool) {
    let set = library.call("SetUpdateChecks", json!({ "on": on })).await;
    assert_eq!(set, Value::Null);
}

async fn by_itself(library: &Library) -> Value {
    library.call("CheckForUpdateByItself", json!({})).await
}

fn app_settings(state: &Path) -> Value {
    let file = state.join(".texlocal-app.json");
    fs::read(file).map_or(json!({}), |bytes| serde_json::from_slice(&bytes).unwrap())
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as u64
}

/// Sets when the app's settings say TeXLocal last asked to some hours ago.
fn last_asked(library: &Library, hours_ago: u64) {
    let state = library.path("state");
    let mut settings = app_settings(&state);
    settings["lastUpdateCheck"] = json!(now() - hours_ago * 60 * 60 * 1000);
    fs::write(state.join(".texlocal-app.json"), settings.to_string()).unwrap();
}

fn listening(service: Arc<Service>) -> (Sessions, Receiver<Value>) {
    let (tx, said) = channel();
    let tx = Mutex::new(tx);
    let listener = Box::new(move |said: String| {
        let _ = tx
            .lock()
            .unwrap()
            .send(serde_json::from_str(&said).unwrap());
    });
    (Sessions::new(service, listener), said)
}

/// The next `updates` section the library publishes.
fn published(said: &Receiver<Value>) -> Value {
    loop {
        let mut said = said.recv_timeout(PATIENCE).expect("a section is published");
        if said["type"] == "library" && said["value"]["type"] == "updates" {
            return said["value"]["value"].take();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn checks_by_itself_start_not_asked_about_and_the_persons_choice_is_published_and_kept() {
    let library = Library::new();
    let state = library.path("state");
    let (_sessions, said) = listening(Arc::clone(&library.service));
    assert_eq!(published(&said), json!({ "checks": "notAsked" }));
    assert_eq!(app_settings(&state).get("updateChecks"), None);

    set_checks(&library, true).await;
    assert_eq!(published(&said), json!({ "checks": "on" }));
    assert_eq!(app_settings(&state)["updateChecks"], "on");
    set_checks(&library, false).await;
    assert_eq!(published(&said), json!({ "checks": "off" }));
    assert_eq!(app_settings(&state)["updateChecks"], "off");

    let again = Service::new(library.path("data"), state, None);
    let (_sessions, said) = listening(Arc::new(again));
    assert_eq!(published(&said), json!({ "checks": "off" }));
}

#[tokio::test]
async fn a_check_the_person_asks_for_runs_whatever_the_setting_says_as_one_request_with_nothing_added()
 {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    let check = library.call("CheckForUpdate", json!({})).await;
    let latest = json!({
        "version": "999.0.0",
        "name": "TeXLocal, newer",
        "notes": "- A grid for tables\n- Git",
        "page": "https://github.com/Banrs/Underleaf/releases/tag/v999.0.0",
    });
    assert_eq!(
        check,
        json!({ "current": RUNNING, "latest": latest, "newer": true })
    );

    let asked = github.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    let mut lines = asked[0].trim_end().split("\r\n");
    assert_eq!(
        lines.next(),
        Some("GET /repos/Banrs/Underleaf/releases/latest HTTP/1.1")
    );
    let mut headers: Vec<(String, &str)> = lines
        .map(|line| line.split_once(": ").unwrap())
        .map(|(name, value)| (name.to_ascii_lowercase(), value))
        .collect();
    headers.sort_unstable();
    let host = format!("127.0.0.1:{}", github.port);
    let [(accept, any), (host_name, asked_host), (agent, curl)] = headers.as_slice() else {
        panic!("{headers:?}");
    };
    assert_eq!((accept.as_str(), *any), ("accept", "*/*"));
    assert_eq!((host_name.as_str(), *asked_host), ("host", host.as_str()));
    assert!(agent == "user-agent" && curl.starts_with("curl/"), "{curl}");

    assert_eq!(
        app_settings(&library.path("state")).get("updateChecks"),
        None
    );
    for (tag, newer) in [(format!("v{RUNNING}"), false), ("v0.0.1".into(), false)] {
        let library = asking(&self::github(200, release(&tag)));
        let check = library.call("CheckForUpdate", json!({})).await;
        assert_eq!(check["newer"], newer, "{tag}");
        assert_eq!(check["latest"]["version"], &tag[1..]);
    }
}

#[tokio::test]
async fn a_check_by_itself_sends_nothing_until_the_person_has_turned_checks_on() {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    assert_eq!(by_itself(&library).await, Value::Null);
    set_checks(&library, false).await;
    assert_eq!(by_itself(&library).await, Value::Null);
    assert_eq!(github.asked(), Vec::<String>::new());
    assert_eq!(
        app_settings(&library.path("state")).get("lastUpdateCheck"),
        None
    );

    set_checks(&library, true).await;
    let check = by_itself(&library).await;
    assert_eq!(
        (&check["newer"], &check["latest"]["version"]),
        (&json!(true), &json!("999.0.0"))
    );
    assert_eq!(github.asked().len(), 1);
    set_checks(&library, false).await;
    last_asked(&library, 48);
    assert_eq!(by_itself(&library).await, Value::Null);
    assert_eq!(github.asked().len(), 1);
}

#[tokio::test]
async fn a_check_by_itself_asks_at_most_once_a_day_counting_a_check_the_person_asked_for() {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    set_checks(&library, true).await;
    let before = now();
    assert_eq!(by_itself(&library).await["newer"], true);
    let noted = app_settings(&library.path("state"))["lastUpdateCheck"]
        .as_u64()
        .unwrap();
    assert!((before..=now()).contains(&noted), "{noted}");
    assert_eq!(by_itself(&library).await, Value::Null);
    last_asked(&library, 23);
    assert_eq!(by_itself(&library).await, Value::Null);
    assert_eq!(github.asked().len(), 1);

    last_asked(&library, 25);
    assert_eq!(by_itself(&library).await["newer"], true);
    assert_eq!(by_itself(&library).await, Value::Null);
    assert_eq!(github.asked().len(), 2);

    last_asked(&library, 25);
    assert_eq!(
        library.call("CheckForUpdate", json!({})).await["newer"],
        true
    );
    assert_eq!(by_itself(&library).await, Value::Null);
    assert_eq!(
        library.call("CheckForUpdate", json!({})).await["newer"],
        true
    );
    assert_eq!(github.asked().len(), 4);
}

#[tokio::test]
async fn no_release_yet_no_network_and_githubs_limit_are_quiet_by_itself_and_said_when_the_person_asks()
 {
    let none_yet = github(404, json!({ "message": "Not Found", "status": "404" }));
    let limit = json!({ "message": "API rate limit exceeded for 203.0.113.7." });
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    for (port, kind, said) in [
        (none_yet.port, ErrorKind::NotFound, "no_release_yet"),
        (closed, ErrorKind::Unavailable, "github_unreachable"),
        (
            github(403, &limit).port,
            ErrorKind::Unavailable,
            "github_turned_away",
        ),
        (
            github(429, &limit).port,
            ErrorKind::Unavailable,
            "github_turned_away",
        ),
    ] {
        let library = Library::new();
        library.service.ask_for_updates_at(port);
        set_checks(&library, true).await;
        assert_eq!(by_itself(&library).await, Value::Null, "{said}");
        let refused = library.service.call("CheckForUpdate", json!({})).await;
        let refused = refused.unwrap_err();
        assert_eq!((refused.kind, refused.message.id), (kind, said));
        assert_eq!(by_itself(&library).await, Value::Null, "{said}");
    }
    assert_eq!(none_yet.asked().len(), 2);
}

#[tokio::test]
async fn an_answer_that_is_no_release_and_none_of_those_is_an_error_whoever_asked() {
    for (github, said) in [
        (github(500, "Server Error"), "update_check_failed"),
        (github(200, "<html>Sign in</html>"), "answer_unread"),
    ] {
        let library = asking(&github);
        set_checks(&library, true).await;
        let alone = library.service.call("CheckForUpdateByItself", json!({}));
        let alone = alone.await.unwrap_err();
        assert_eq!(
            (alone.kind, alone.message.id),
            (ErrorKind::Unavailable, said)
        );
        let asked = library.service.call("CheckForUpdate", json!({})).await;
        assert_eq!(asked.unwrap_err().message.id, said);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_way_in_takes_no_request_that_checks_for_an_update_or_sets_the_switch() {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    let (sessions, _said) = listening(Arc::clone(&library.service));
    for (command, args) in [
        ("SetUpdateChecks", json!({ "on": true })),
        ("CheckForUpdate", json!({})),
        ("CheckForUpdateByItself", json!({})),
    ] {
        let refused = sessions.ask(1, command, args).await.unwrap_err();
        assert_eq!(
            (refused.kind, refused.message.id),
            (ErrorKind::NotFound, "unknown_command"),
            "{command}"
        );
    }
    assert_eq!(github.asked(), Vec::<String>::new());
    assert_eq!(app_settings(&library.path("state")), json!({}));
}
