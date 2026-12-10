//! A program's latest release on GitHub: its download for this computer, fetched with curl over HTTPS, checked against
//! the digest GitHub gives, and unpacked with tar, which reads a zip on a Mac.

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
    if crate::sha256(&std::fs::read(&archive)?) != digest {
        return Err(CoreError::internal(messages::download_mismatch(program)));
    }
    extract(processes, program, &archive, into, path_env).await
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
    match process::run(processes, None, curl(url, to, path_env), None).await? {
        (0, ..) => Ok(()),
        (6 | 7, ..) => Err(CoreError::unavailable(messages::github_unreachable(
            program,
        ))),
        (28, ..) => Err(CoreError::unavailable(messages::download_stalled(program))),
        (_, out, _) => Err(CoreError::internal(messages::download_failed(
            program,
            said(&out),
        ))),
    }
}

fn curl(url: &str, to: &Path, path_env: &str) -> Command {
    let mut command = process::tool(Path::new("/usr/bin/curl"), path_env);
    command
        // Not the person's ~/.curlrc, which must come first to be skipped.
        .arg("--disable")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--connect-timeout", "30"])
        .args(["--speed-limit", "1000", "--speed-time", "60"])
        .arg("--output")
        .arg(to)
        .arg(url);
    command
}
