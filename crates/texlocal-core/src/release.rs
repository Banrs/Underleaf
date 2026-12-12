//! A program's latest release on GitHub: its download for this computer, fetched with curl over HTTPS, checked against
//! the digest GitHub's API gives for it, and unpacked with tar, which reads a zip on a Mac. What GitHub's API says of
//! a latest release is also read alone, by the check for an update of TeXLocal itself, which fetches nothing more.

use std::path::Path;

use serde::Deserialize;
use tempfile::TempDir;
use tokio::process::Command;

use crate::curl::{self, HTTPS, LOOPBACK, Unanswered};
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

/// A download that curl was asked for, by how the request ended.
fn of_download(program: &str, ended: Result<u16, Unanswered>) -> Result<(), CoreError> {
    let failed = |said| CoreError::internal(messages::download_failed(program, said));
    Err(match ended {
        Ok(200..=299) => return Ok(()),
        // GitHub's API answers so to a network that has asked more often than it allows one without an account.
        Ok(403 | 429) => CoreError::unavailable(messages::github_turned_away(program)),
        Ok(status) => failed(format!("HTTP {status}")),
        Err(Unanswered::Unreachable) => {
            CoreError::unavailable(messages::github_unreachable(program))
        }
        Err(Unanswered::Stalled) => CoreError::unavailable(messages::download_stalled(program)),
        Err(Unanswered::Otherwise(said)) => failed(said),
    })
}

async fn fetch(
    processes: &Processes,
    program: &str,
    url: &str,
    to: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let curl = curl(url, &HTTPS, path_env);
    of_download(
        program,
        curl::status(processes, None, curl, to, None).await?,
    )
}

/// The status and body of what GitHub's API answers at `latest`, the URL of a repository's latest release, or how
/// curl ended without an answer. With `stand_in`, a test's server at that port of the loopback is asked in GitHub's
/// place.
pub(crate) async fn described(
    processes: &Processes,
    latest: &str,
    stand_in: Option<u16>,
    path_env: &str,
) -> Result<Result<(u16, Vec<u8>), Unanswered>, CoreError> {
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
    let body = tempfile::NamedTempFile::new()?;
    Ok(
        match curl::status(processes, None, curl, body.path(), None).await? {
            Ok(status) => Ok((status, std::fs::read(body.path())?)),
            Err(unanswered) => Err(unanswered),
        },
    )
}

fn curl(url: &str, protocols: &[&str], path_env: &str) -> Command {
    let mut command = curl::curl(path_env);
    command
        .arg("--location")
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
    fn a_download_that_wasnt_fetched_says_why() {
        let curls = "curl: (63) Maximum file size exceeded";
        for (ended, said) in [
            (Ok(500), "download_failed"),
            (Ok(429), "github_turned_away"),
            (Err(Unanswered::Otherwise(curls.into())), "download_failed"),
            (Err(Unanswered::Unreachable), "github_unreachable"),
            (Err(Unanswered::Stalled), "download_stalled"),
        ] {
            let refused = of_download("Pandoc", ended).unwrap_err();
            assert_eq!(refused.message.id, said);
        }
        of_download("Pandoc", Ok(200)).unwrap();
    }
}
