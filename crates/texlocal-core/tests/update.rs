mod common;

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{Asks, Library, PATIENCE, Served};
use serde_json::{Value, json};
use texlocal_core::ErrorKind;
use texlocal_core::service::Service;
use texlocal_core::session::Sessions;

const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// GitHub's API on the loopback, answering every request alike.
fn github(status: u16, body: impl ToString) -> Served {
    let body = body.to_string();
    common::serve(move |_| (status, body.clone()))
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
fn asking(github: &Served) -> Library {
    let library = Library::new();
    library.service.ask_for_updates_at(github.port);
    library
}

fn set_checks(library: &Library, on: bool) {
    let set = library.call("SetUpdateChecks", json!({ "on": on }));
    assert_eq!(set, Value::Null);
}

fn by_itself(library: &Library) -> Value {
    library.call("CheckForUpdateByItself", json!({}))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as u64
}

/// Sets when the app's settings say TeXLocal last asked to some hours ago.
fn last_asked(library: &Library, hours_ago: u64) {
    let mut settings = library.app_settings();
    settings["lastUpdateCheck"] = json!(now() - hours_ago * 60 * 60 * 1000);
    library.set_app_settings(&settings);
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
    let (listener, said) = common::listener();
    let _sessions = Sessions::new(Arc::clone(&library.service), listener);
    assert_eq!(published(&said), json!({ "checks": "notAsked" }));
    assert_eq!(library.app_settings().get("updateChecks"), None);

    set_checks(&library, true);
    assert_eq!(published(&said), json!({ "checks": "on" }));
    assert_eq!(library.app_settings()["updateChecks"], "on");
    set_checks(&library, false);
    assert_eq!(published(&said), json!({ "checks": "off" }));
    assert_eq!(library.app_settings()["updateChecks"], "off");

    let again = Service::new(library.path("data"), library.path("state"), None);
    let (listener, said) = common::listener();
    let _sessions = Sessions::new(Arc::new(again), listener);
    assert_eq!(published(&said), json!({ "checks": "off" }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_the_person_asks_for_runs_whatever_the_setting_says_as_one_request_with_nothing_added()
 {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    let check = library.call("CheckForUpdate", json!({}));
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

    assert_eq!(library.app_settings().get("updateChecks"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_by_itself_sends_nothing_until_the_person_has_turned_checks_on() {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    assert_eq!(by_itself(&library), Value::Null);
    set_checks(&library, false);
    assert_eq!(by_itself(&library), Value::Null);
    assert_eq!(github.asked(), Vec::<String>::new());
    assert_eq!(library.app_settings().get("lastUpdateCheck"), None);

    set_checks(&library, true);
    let check = by_itself(&library);
    assert_eq!(check["newer"], true);
    assert_eq!(check["latest"]["version"], "999.0.0");
    assert_eq!(github.asked().len(), 1);
    set_checks(&library, false);
    last_asked(&library, 48);
    assert_eq!(by_itself(&library), Value::Null);
    assert_eq!(github.asked().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_by_itself_asks_at_most_once_a_day_counting_a_check_the_person_asked_for() {
    let github = github(200, release("v999.0.0"));
    let library = asking(&github);
    set_checks(&library, true);
    let before = now();
    assert_eq!(by_itself(&library)["newer"], true);
    let noted = library.app_settings()["lastUpdateCheck"].as_u64().unwrap();
    assert!((before..=now()).contains(&noted), "{noted}");
    assert_eq!(by_itself(&library), Value::Null);
    last_asked(&library, 23);
    assert_eq!(by_itself(&library), Value::Null);
    assert_eq!(github.asked().len(), 1);

    last_asked(&library, 25);
    assert_eq!(by_itself(&library)["newer"], true);
    assert_eq!(by_itself(&library), Value::Null);
    assert_eq!(github.asked().len(), 2);

    last_asked(&library, 25);
    assert_eq!(library.call("CheckForUpdate", json!({}))["newer"], true);
    assert_eq!(by_itself(&library), Value::Null);
    assert_eq!(library.call("CheckForUpdate", json!({}))["newer"], true);
    assert_eq!(github.asked().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_release_yet_no_network_and_githubs_limit_are_quiet_by_itself_and_said_when_the_person_asks()
 {
    use ErrorKind::{NotFound, Unavailable};
    let none_yet = github(404, json!({ "message": "Not Found", "status": "404" }));
    let limit = json!({ "message": "API rate limit exceeded for 203.0.113.7." });
    let limited = [403, 429].map(|status| github(status, &limit).port);
    for (port, kind, said) in [
        (none_yet.port, NotFound, "no_release_yet"),
        (common::closed_port(), Unavailable, "github_unreachable"),
        (limited[0], Unavailable, "github_turned_away"),
        (limited[1], Unavailable, "github_turned_away"),
    ] {
        let library = Library::new();
        library.service.ask_for_updates_at(port);
        set_checks(&library, true);
        assert_eq!(by_itself(&library), Value::Null, "{said}");
        let refused = library.refusal("CheckForUpdate", json!({}));
        assert_eq!(refused.kind_and_id(), (kind, said));
        assert_eq!(by_itself(&library), Value::Null, "{said}");
    }
    assert_eq!(none_yet.asked().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_no_release_and_none_of_those_is_an_error_whoever_asked() {
    for (github, said) in [
        (github(500, "Server Error"), "update_check_failed"),
        (github(200, "<html>Sign in</html>"), "answer_unread"),
    ] {
        let library = asking(&github);
        set_checks(&library, true);
        for check in ["CheckForUpdateByItself", "CheckForUpdate"] {
            let refused = library.refusal(check, json!({}));
            let expected = (ErrorKind::Unavailable, said);
            assert_eq!(refused.kind_and_id(), expected, "{check}");
        }
    }
}
