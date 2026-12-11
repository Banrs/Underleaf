//! Whether a newer TeXLocal has been released: the one thing TeXLocal sends by itself, and only once the person has
//! turned it on. A check is one request to GitHub's API for this repository's latest release, made as `release.rs`
//! makes one for a program to install, and it says nothing of the person, the Mac or a project. The core downloads
//! nothing and runs nothing for an update: it answers with the release's version, its name and notes as text to show,
//! and its page among this repository's releases for the person to open.

use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::agents::now;
use crate::error::CoreError;
use crate::messages;
use crate::release::{self, Unfetched};
use crate::service::{LibrarySection, Service};
use crate::settings::AppSettings;

const RELEASE: &str = "https://api.github.com/repos/Banrs/Underleaf/releases/latest";
/// A release's page, before its tag.
const PAGE: &str = "https://github.com/Banrs/Underleaf/releases/tag/";
/// The version that is running. It is the workspace's, which a test in `texlocal-ffi` holds the app's to.
const RUNNING: &str = env!("CARGO_PKG_VERSION");
const TEXLOCAL: &str = "TeXLocal";
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// The most characters a tag that is a version has.
const TAG: usize = 32;
/// The most characters shown of a release's name, and of its notes.
const NAME: usize = 100;
const NOTES: usize = 2000;

// Whether TeXLocal may check for an update by itself: not before the person has been asked, then as they chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChecks {
    #[default]
    NotAsked,
    On,
    Off,
}

impl UpdateChecks {
    pub(crate) fn is_not_asked(&self) -> bool {
        *self == Self::NotAsked
    }
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct UpdatesState {
    checks: UpdateChecks,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct UpdateCheck {
    // The version of TeXLocal that is running.
    current: String,
    // The latest release, unless it is a draft or a pre-release, or its tag isn't a version.
    latest: Option<Released>,
    // Whether that release is newer than the version running.
    newer: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub(crate) struct Released {
    version: String,
    // Its name, or its tag when it has none, and its notes, each cut short. They are text to show as it is.
    name: String,
    notes: String,
    // Its page among this repository's releases, for the person to open.
    page: String,
}

/// What GitHub's API says of a release, as much of it as is read. Its own URLs and its downloads are left unread.
#[derive(Deserialize)]
struct Described {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// The numbers of a version as a release's tag or the workspace gives it: digits between dots, after the `v` a tag
/// may begin with, read without the zeros it ends with, so 0.3 and 0.3.0 are one version. Anything else is no
/// version, a pre-release's `0.3.0-beta.1` too.
fn version(text: &str) -> Option<Vec<u32>> {
    if text.len() > TAG {
        return None;
    }
    let numbers = text.strip_prefix('v').unwrap_or(text);
    let number = |part: &str| {
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| part.parse().ok()).flatten()
    };
    let numbers: Option<Vec<u32>> = numbers.split('.').map(number).collect();
    let mut numbers = numbers?;
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    Some(numbers)
}

/// Whether a release's tag is a later version than the one running, each number compared as a number.
fn newer(tag: &str, running: &str) -> bool {
    matches!((version(tag), version(running)), (Some(tag), Some(running)) if tag > running)
}

/// The start of a text someone else wrote, for showing: its line ends as LF, without other control characters, and
/// cut after `most` characters with an ellipsis.
fn shown(text: &str, most: usize) -> String {
    let text = crate::lf(text.trim().to_owned());
    let mut kept = text
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control());
    let mut shown: String = kept.by_ref().take(most).collect();
    if kept.next().is_some() {
        shown.push('…');
    }
    shown
}

/// What an answer of GitHub's API says of the latest release, for a TeXLocal of the version `running`. The page is
/// the tag's among this repository's releases, whatever URL the answer names.
fn read(answer: &[u8], running: &str) -> Option<UpdateCheck> {
    let described: Described = serde_json::from_slice(answer).ok()?;
    let tag = described.tag_name.as_str();
    let offered = !described.draft && !described.prerelease && version(tag).is_some();
    let latest = offered.then(|| {
        let name = described.name.as_deref().unwrap_or_default();
        let name = name.lines().next().unwrap_or_default().trim();
        Released {
            version: tag.strip_prefix('v').unwrap_or(tag).to_owned(),
            name: shown(if name.is_empty() { tag } else { name }, NAME),
            notes: shown(described.body.as_deref().unwrap_or_default(), NOTES),
            page: format!("{PAGE}{tag}"),
        }
    });
    Some(UpdateCheck {
        current: running.to_owned(),
        newer: latest.is_some() && newer(tag, running),
        latest,
    })
}

/// Whether a day has passed since TeXLocal last asked. A time that hasn't come is no record of having asked.
fn due(asked: Option<u64>, now: u64) -> bool {
    let a_day = A_DAY.as_millis() as u64;
    asked.is_none_or(|asked| now.checked_sub(asked).is_none_or(|since| since >= a_day))
}

/// Asks for the latest release, once the time is noted beside the app's settings, so a request that learns nothing
/// counts as one too.
async fn ask(service: &Service, now: u64) -> Result<Result<UpdateCheck, Unfetched>, CoreError> {
    AppSettings::update(&service.state_dir, |app| app.last_update_check = Some(now))?;
    let (processes, path_env) = (&service.processes, service.tool_paths().0);
    let stand_in = service.update_stand_in();
    let answer = match release::described(processes, RELEASE, stand_in, &path_env).await? {
        Ok(answer) => answer,
        Err(unfetched) => return Ok(Err(unfetched)),
    };
    let unread = || CoreError::unavailable(messages::answer_unread("GitHub"));
    read(&answer, RUNNING).map(Ok).ok_or_else(unread)
}

fn failed(said: String) -> CoreError {
    CoreError::unavailable(messages::update_check_failed(said))
}

/// A check the person asked for. It runs whatever the setting says, and says why when it learns of no release.
pub(crate) async fn check(service: &Service) -> Result<UpdateCheck, CoreError> {
    let _one = service.update_check.lock().await;
    ask(service, now())
        .await?
        .map_err(|unfetched| match unfetched {
            Unfetched::Answered(404, _) => CoreError::not_found(messages::no_release_yet()),
            Unfetched::Unreachable | Unfetched::Stalled => {
                CoreError::unavailable(messages::github_unreachable(TEXLOCAL))
            }
            turned_away if turned_away.turned_away() => {
                CoreError::unavailable(messages::github_turned_away(TEXLOCAL))
            }
            Unfetched::Answered(_, said) | Unfetched::Otherwise(said) => failed(said),
        })
}

/// A check TeXLocal makes by itself: only once the person has turned such checks on, and at most once a day, counting
/// a check they asked for. It answers nothing when it doesn't ask, and when there is no release yet, GitHub can't be
/// reached or GitHub turned the request away.
pub(crate) async fn check_by_itself(service: &Service) -> Result<Option<UpdateCheck>, CoreError> {
    let _one = service.update_check.lock().await;
    let app = AppSettings::read(&service.state_dir);
    let now = now();
    if app.update_checks != UpdateChecks::On || !due(app.last_update_check, now) {
        return Ok(None);
    }
    match ask(service, now).await? {
        Ok(check) => Ok(Some(check)),
        Err(Unfetched::Unreachable | Unfetched::Stalled | Unfetched::Answered(404, _)) => Ok(None),
        Err(turned_away) if turned_away.turned_away() => Ok(None),
        Err(Unfetched::Answered(_, said) | Unfetched::Otherwise(said)) => Err(failed(said)),
    }
}

impl Service {
    pub(crate) fn set_update_checks(&self, on: bool) -> Result<(), CoreError> {
        let checks = if on {
            UpdateChecks::On
        } else {
            UpdateChecks::Off
        };
        AppSettings::update(&self.state_dir, |app| app.update_checks = checks)?;
        self.publish_updates();
        Ok(())
    }

    pub(crate) fn publish_updates(&self) {
        let checks = AppSettings::read(&self.state_dir).update_checks;
        self.publish_section(LibrarySection::Updates(UpdatesState { checks }));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn versions_are_compared_by_their_numbers_so_0_10_0_is_newer_than_0_9_2() {
        for (tag, running) in [
            ("0.10.0", "0.9.2"),
            ("v0.10.0", "0.9.2"),
            ("v0.2.1", "0.2.0"),
            ("v0.3", "0.2.9"),
            ("v1", "0.99.99"),
            ("v0.2.0.1", "0.2.0"),
            ("v10.0.0", "9.0.0"),
        ] {
            assert!(newer(tag, running), "{tag} after {running}");
            assert!(!newer(running, tag), "{running} after {tag}");
        }
        for (tag, running) in [("v0.2.0", "0.2.0"), ("v0.2", "0.2.0"), ("0.2.0.0", "0.2")] {
            assert!(!newer(tag, running), "{tag} after {running}");
        }
    }

    #[test]
    fn a_tag_that_isnt_a_version_is_newer_than_nothing() {
        let long = format!("v{}1", "0".repeat(TAG));
        for tag in [
            "",
            "v",
            "latest",
            "nightly-2026-12-11",
            "v1.0.0-beta.1",
            "v1.0.0rc1",
            "1.0.0+build",
            "V9.0.0",
            "vv9.0.0",
            "v9..0",
            "v9.0.",
            ".9",
            "v+9.0",
            "v9.0 ",
            "v9/../../x",
            "v99999999999.0",
            long.as_str(),
        ] {
            assert_eq!(version(tag), None, "{tag:?}");
            assert!(!newer(tag, "0.2.0"), "{tag:?}");
        }
        assert!(!newer("v9.0.0", "0.3.0-dev"));
    }

    fn answer(release: serde_json::Value) -> Option<UpdateCheck> {
        read(release.to_string().as_bytes(), "0.2.0")
    }

    #[test]
    fn a_release_is_read_as_its_version_its_name_and_notes_and_its_page() {
        let check = answer(json!({
            "tag_name": "v0.10.0",
            "name": "TeXLocal 0.10",
            "body": "## New\r\n\r\n- A grid for tables\r\n",
            "draft": false,
            "prerelease": false,
            "assets": [{ "name": "TeXLocal-0.10.0-4012.zip", "browser_download_url": "https://example.com/x.zip" }],
        }));
        let latest = Released {
            version: "0.10.0".into(),
            name: "TeXLocal 0.10".into(),
            notes: "## New\n\n- A grid for tables".into(),
            page: "https://github.com/Banrs/Underleaf/releases/tag/v0.10.0".into(),
        };
        let expected = UpdateCheck {
            current: "0.2.0".into(),
            latest: Some(latest),
            newer: true,
        };
        assert_eq!(check, Some(expected));

        let same = answer(json!({ "tag_name": "0.2.0", "name": null, "body": null })).unwrap();
        assert!(!same.newer);
        let latest = same.latest.unwrap();
        assert_eq!(
            (latest.version.as_str(), latest.name.as_str()),
            ("0.2.0", "0.2.0")
        );
        assert_eq!(latest.notes, "");
        assert_eq!(
            latest.page,
            "https://github.com/Banrs/Underleaf/releases/tag/0.2.0"
        );
        assert!(!answer(json!({ "tag_name": "v0.1.9" })).unwrap().newer);
    }

    #[test]
    fn a_draft_a_pre_release_and_a_tag_that_isnt_a_version_are_never_offered() {
        let nothing = UpdateCheck {
            current: "0.2.0".into(),
            latest: None,
            newer: false,
        };
        for release in [
            json!({ "tag_name": "v9.0.0", "draft": true }),
            json!({ "tag_name": "v9.0.0", "prerelease": true }),
            json!({ "tag_name": "v9.0.0-beta.1" }),
            json!({ "tag_name": "nightly" }),
        ] {
            assert_eq!(
                answer(release.clone()).as_ref(),
                Some(&nothing),
                "{release}"
            );
        }
        for unread in ["", "<html>", "[]", r#"{"message": "Not Found"}"#] {
            assert_eq!(read(unread.as_bytes(), "0.2.0"), None, "{unread}");
        }
    }

    #[test]
    fn a_releases_page_is_its_tags_among_this_repositorys_whatever_url_the_answer_names() {
        for elsewhere in [
            "https://example.com/Banrs/Underleaf/releases/tag/v9.0.0",
            "https://github.com/someone/else/releases/tag/v9.0.0",
            "https://github.com/Banrs/Underleaf/releases/tag/v9.0.0/../../../../someone/else",
            "http://github.com/Banrs/Underleaf/releases/tag/v9.0.0",
            "javascript:alert(1)",
        ] {
            let check = answer(json!({ "tag_name": "v9.0.0", "html_url": elsewhere })).unwrap();
            let page = check.latest.unwrap().page;
            assert_eq!(
                page,
                "https://github.com/Banrs/Underleaf/releases/tag/v9.0.0"
            );
        }
    }

    #[test]
    fn a_releases_name_and_notes_are_kept_short_as_text_without_control_characters() {
        let check = answer(json!({
            "tag_name": "v9.0.0",
            "name": format!("  {}\nsecond line", "n".repeat(NAME + 20)),
            "body": format!("One\u{1b}[31m\ttwo\u{0}\r\n{}", "é".repeat(NOTES)),
        }));
        let latest = check.unwrap().latest.unwrap();
        assert_eq!(latest.name, format!("{}…", "n".repeat(NAME)));
        let notes = format!("One[31m\ttwo\n{}…", "é".repeat(NOTES - 12));
        assert_eq!(latest.notes, notes);
        assert_eq!(latest.notes.chars().count(), NOTES + 1);
    }

    #[test]
    fn a_check_by_itself_is_due_a_day_after_the_last_and_when_none_is_on_record() {
        let a_day = A_DAY.as_millis() as u64;
        let now = 400 * a_day;
        assert!(due(None, now));
        assert!(!due(Some(now), now));
        assert!(!due(Some(now - a_day + 1), now));
        assert!(due(Some(now - a_day), now));
        assert!(due(Some(now + 5), now));
    }
}
