//! A program's latest release on GitHub: its download for this computer, fetched with curl over HTTPS, checked against
//! the digest GitHub's API gives for it, and unpacked with tar, which reads a zip on a Mac. What GitHub's API says of
//! a latest release is also read alone, by the check for an update of TeXLocal itself, which fetches nothing more.

use std::path::Path;

use serde::Deserialize;
use tempfile::TempDir;
use tokio::process::Command;

use crate::error::CoreError;
use crate::messages;
use crate::packages::{run, said};
use crate::process::{self, Processes};

#[derive(Deserialize)]
pub(crate) struct Release {
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

/// The URL and SHA-256 of the download whose name starts and ends as given.
pub(crate) fn download<'a>(
    release: &'a Release,
    (start, end): (&str, &str),
) -> Option<(&'a str, &'a str)> {
    let mut assets = release.assets.iter();
    let asset = assets.find(|a| a.name.starts_with(start) && a.name.ends_with(end))?;
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    Some((&asset.browser_download_url, digest))
}

/// A folder to unpack into beside `target`, where the program goes once it is ready, after removing what unfinished
/// installs left there.
pub(crate) fn beside(target: &Path, unfinished: &str) -> Result<TempDir, CoreError> {
    let parent = target.parent().expect("a program's folder is in another");
    std::fs::create_dir_all(parent)?;
    for entry in std::fs::read_dir(parent)?.filter_map(Result::ok) {
        if entry.file_name().to_string_lossy().starts_with(unfinished) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    let builder = tempfile::Builder::new()
        .prefix(unfinished)
        .tempdir_in(parent);
    Ok(builder?)
}

/// Unpacks into `into` the download of the latest release at `latest` named as `named`.
pub(crate) async fn unpack(
    processes: &Processes,
    program: &str,
    latest: &str,
    named: (&str, &str),
    into: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let release = into.join("release.json");
    fetch(processes, program, latest, &release, path_env).await?;
    let release = serde_json::from_slice(&std::fs::read(&release)?)
        .map_err(|err| CoreError::internal(messages::unexpected(err)))?;
    let (url, digest) = download(&release, named)
        .ok_or_else(|| CoreError::internal(messages::no_download(program)))?;
    let archive = into.join("download");
    fetch(processes, program, url, &archive, path_env).await?;
    check(program, &archive, digest)?;
    extract(processes, program, &archive, into, path_env).await
}

/// Refuses a download that isn't the file its SHA-256 says.
fn check(program: &str, archive: &Path, digest: &str) -> Result<(), CoreError> {
    if crate::sha256(&std::fs::read(archive)?) != digest {
        return Err(CoreError::internal(messages::download_mismatch(program)));
    }
    Ok(())
}

pub(crate) async fn extract(
    processes: &Processes,
    program: &str,
    archive: &Path,
    into: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let mut tar = process::tool(Path::new("/usr/bin/tar"), path_env);
    tar.arg("-xf").arg(archive).arg("-C").arg(into);
    match run(processes, None, tar).await? {
        (0, _) => Ok(()),
        (_, out) => Err(CoreError::internal(messages::unpack_failed(
            program,
            said(&out),
        ))),
    }
}

const GITHUB_API: &str = "https://api.github.com";
const HTTPS: [&str; 4] = ["--proto", "=https", "--proto-redir", "=https"];
/// Plain HTTP for a server on the loopback, never through a proxy or a redirect.
const LOOPBACK: [&str; 8] = [
    "--proto",
    "=http",
    "--proto-redir",
    "=http",
    "--noproxy",
    "*",
    "--max-redirs",
    "0",
];

/// How curl ended without fetching what it was asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unfetched {
    /// Nothing answered: there is no network, or no such host.
    Unreachable,
    Stalled,
    /// An answer that was a refusal, by its status, such as 404, with curl's own lines.
    Answered(u16, String),
    /// Anything else, in curl's own lines.
    Otherwise(String),
}

impl Unfetched {
    /// How a run of curl ended, from the code it ended with and what it said on its errors.
    fn unless_fetched(code: i32, said: &str) -> Result<(), Self> {
        let curl = || {
            let curl: Vec<&str> = said
                .lines()
                .filter(|line| line.starts_with("curl:"))
                .collect();
            self::said(&curl.join("\n")).to_owned()
        };
        match (code, answered(said)) {
            (0, _) => Ok(()),
            (6 | 7, _) => Err(Self::Unreachable),
            (28, _) => Err(Self::Stalled),
            (_, Some(status)) => Err(Self::Answered(status, curl())),
            _ => Err(Self::Otherwise(curl())),
        }
    }

    /// Whether GitHub's API turned the request away: its documentation gives 403 and 429 as its answers to a network
    /// that has asked more often than it allows one without an account, 60 times an hour.
    pub(crate) fn turned_away(&self) -> bool {
        matches!(self, Self::Answered(403 | 429, _))
    }

    fn of_download(self, program: &str) -> CoreError {
        match self {
            Self::Unreachable => CoreError::unavailable(messages::github_unreachable(program)),
            Self::Stalled => CoreError::unavailable(messages::download_stalled(program)),
            Self::Answered(403 | 429, _) => {
                CoreError::unavailable(messages::github_turned_away(program))
            }
            Self::Answered(_, said) | Self::Otherwise(said) => {
                CoreError::internal(messages::download_failed(program, said))
            }
        }
    }
}

async fn fetch(
    processes: &Processes,
    program: &str,
    url: &str,
    to: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let mut curl = curl(url, &HTTPS, path_env);
    curl.arg("--output").arg(to);
    match fetched(processes, curl).await? {
        Ok(_) => Ok(()),
        Err(unfetched) => Err(unfetched.of_download(program)),
    }
}

/// What GitHub's API answers at `latest`, the URL of a repository's latest release, or how curl ended without an
/// answer. With `stand_in`, a test's server at that port of the loopback is asked in GitHub's place.
pub(crate) async fn described(
    processes: &Processes,
    latest: &str,
    stand_in: Option<u16>,
    path_env: &str,
) -> Result<Result<Vec<u8>, Unfetched>, CoreError> {
    let mut curl = match stand_in {
        None => curl(latest, &HTTPS, path_env),
        Some(port) => {
            let path = latest.strip_prefix(GITHUB_API).unwrap_or_default();
            let url = format!("http://127.0.0.1:{port}{path}");
            curl(&url, &LOOPBACK, path_env)
        }
    };
    // No more than is kept of what a program writes.
    curl.args(["--max-filesize", &process::MAX_OUTPUT.to_string()]);
    fetched(processes, curl).await
}

/// What curl wrote, once it has fetched what it was asked for, or how it ended without.
async fn fetched(
    processes: &Processes,
    curl: Command,
) -> Result<Result<Vec<u8>, Unfetched>, CoreError> {
    let ran = process::run_apart(processes, None, curl, None).await?;
    let said = crate::lossy_string(ran.err);
    Ok(Unfetched::unless_fetched(ran.code, &said).map(|()| ran.out))
}

/// The status curl said an answer had when it failed for it. What curl ended with isn't asked, since curl 8.5.0 ends
/// with 22 after saying so and macOS 26's with 56.
fn answered(out: &str) -> Option<u16> {
    let mut answers = out.lines().filter_map(|line| {
        let (_, said) = line.strip_prefix("curl: (")?.split_once(") ")?;
        let status = said.strip_prefix("The requested URL returned error: ")?;
        status.get(..3)?.parse().ok()
    });
    answers.next()
}

fn curl(url: &str, protocols: &[&str], path_env: &str) -> Command {
    let mut command = process::tool(Path::new("/usr/bin/curl"), path_env);
    command
        // Not the person's ~/.curlrc, which must come first to be skipped.
        .arg("--disable")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(protocols)
        .args(["--connect-timeout", "30"])
        .args(["--speed-limit", "1000", "--speed-time", "60"])
        .arg(url);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_is_refused_unless_it_is_the_file_its_digest_says() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("download");
        std::fs::write(&archive, "abc").unwrap();
        // The SHA-256 of `abc` in FIPS 180-2.
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        check("Pandoc", &archive, digest).unwrap();
        std::fs::write(&archive, "abd").unwrap();
        let refused = check("Pandoc", &archive, digest).unwrap_err();
        assert_eq!(refused.message.id, "download_mismatch");
    }

    #[test]
    fn an_answer_of_403_or_429_is_told_apart_from_curls_other_failures() {
        let ended = |code, out: &str| Unfetched::unless_fetched(code, out).unwrap_err();
        let refused = |status| format!("curl: (22) The requested URL returned error: {status}");
        assert!(ended(22, &refused(403)).turned_away());
        assert!(ended(56, "curl: (56) The requested URL returned error: 403").turned_away());
        assert!(ended(22, &format!("{{}}\n{}", refused(429))).turned_away());
        assert_eq!(
            ended(22, &refused(404)),
            Unfetched::Answered(404, refused(404))
        );
        assert!(!ended(22, &refused(404)).turned_away());
        let other = ended(35, "curl: (35) error: 403");
        assert_eq!(other, Unfetched::Otherwise("curl: (35) error: 403".into()));
    }

    #[test]
    fn a_run_of_curl_ends_fetched_unreachable_stalled_or_in_its_own_words() {
        assert_eq!(Unfetched::unless_fetched(0, ""), Ok(()));
        for code in [6, 7] {
            let ended = Unfetched::unless_fetched(code, "curl: (7) Failed to connect");
            assert_eq!(ended, Err(Unfetched::Unreachable));
        }
        let stalled = Unfetched::unless_fetched(28, "curl: (28) Operation too slow");
        assert_eq!(stalled, Err(Unfetched::Stalled));
        let curls = "curl: (63) Maximum file size exceeded";
        let other = Unfetched::unless_fetched(63, &format!("written so far\n{curls}")).unwrap_err();
        assert_eq!(other, Unfetched::Otherwise(curls.into()));
        for (unfetched, said) in [
            (other, "download_failed"),
            (Unfetched::Answered(500, String::new()), "download_failed"),
            (
                Unfetched::Answered(429, String::new()),
                "github_turned_away",
            ),
            (Unfetched::Unreachable, "github_unreachable"),
            (Unfetched::Stalled, "download_stalled"),
        ] {
            assert_eq!(unfetched.of_download("Pandoc").message.id, said);
        }
    }
}
