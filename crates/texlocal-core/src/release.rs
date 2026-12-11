//! A program's latest release on GitHub: its download for this computer, fetched with curl over HTTPS, checked against
//! the digest GitHub's API gives for it, and unpacked with tar, which reads a zip on a Mac.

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

async fn fetch(
    processes: &Processes,
    program: &str,
    url: &str,
    to: &Path,
    path_env: &str,
) -> Result<(), CoreError> {
    let mut curl = curl(url, path_env);
    curl.arg("--output").arg(to);
    fetched(processes, program, curl).await.map(drop)
}

/// What curl wrote, once it has fetched what it was asked.
async fn fetched(processes: &Processes, program: &str, curl: Command) -> Result<String, CoreError> {
    match process::run(processes, None, curl, None).await? {
        (0, out, _) => Ok(out),
        (6 | 7, ..) => Err(CoreError::unavailable(messages::github_unreachable(
            program,
        ))),
        (28, ..) => Err(CoreError::unavailable(messages::download_stalled(program))),
        (_, out, _) if turned_away(&out) => Err(CoreError::unavailable(
            messages::github_turned_away(program),
        )),
        (_, out, _) => {
            // curl's own lines, without what it was asked to write.
            let curl: Vec<&str> = out
                .lines()
                .filter(|line| line.starts_with("curl:"))
                .collect();
            let said = said(&curl.join("\n")).to_owned();
            Err(CoreError::internal(messages::download_failed(
                program, said,
            )))
        }
    }
}

/// Whether curl said the answer was 403 or 429, which GitHub's documentation gives as its API's answers to a network
/// that has asked more often than it allows one without an account, 60 times an hour. What curl ended with isn't asked,
/// since curl 8.5.0 ends with 22 after saying so and macOS 26's with 56.
fn turned_away(out: &str) -> bool {
    let mut answers = out.lines().filter_map(|line| {
        let (_, said) = line.strip_prefix("curl: (")?.split_once(") ")?;
        said.strip_prefix("The requested URL returned error: ")
    });
    answers.any(|answer| matches!(answer, "403" | "429"))
}

fn curl(url: &str, path_env: &str) -> Command {
    let mut command = process::tool(Path::new("/usr/bin/curl"), path_env);
    command
        // Not the person's ~/.curlrc, which must come first to be skipped.
        .arg("--disable")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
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
        assert!(turned_away(
            "curl: (22) The requested URL returned error: 403"
        ));
        assert!(turned_away(
            "curl: (56) The requested URL returned error: 403"
        ));
        assert!(turned_away(
            "{}\ncurl: (22) The requested URL returned error: 429"
        ));
        assert!(!turned_away(
            "curl: (22) The requested URL returned error: 404"
        ));
        assert!(!turned_away("curl: (35) error: 403"));
    }
}
