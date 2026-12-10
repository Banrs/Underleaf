//! A program's latest release on GitHub: its download for this computer, fetched with curl over HTTPS, checked against
//! the digest GitHub gives where its API is asked, and unpacked with tar, which reads a zip on a Mac.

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

/// The tag of a repository's latest release, from where GitHub's `releases/latest` page redirects, without its API,
/// which allows a computer 60 calls an hour.
pub(crate) async fn latest_tag(
    processes: &Processes,
    program: &str,
    repository: &str,
    path_env: &str,
) -> Result<String, CoreError> {
    let mut curl = curl(&format!("{repository}/releases/latest"), path_env);
    curl.args(["--head", "--output", "/dev/null"]);
    curl.args(["--write-out", "%{url_effective}\n"]);
    let redirected = fetched(processes, program, curl).await?;
    tag(&redirected).ok_or_else(|| CoreError::internal(messages::no_download(program)))
}

/// The tag a release page's URL ends in, if it is only letters, digits, dots and dashes.
fn tag(url: &str) -> Option<String> {
    let (_, tag) = url.lines().next()?.trim().rsplit_once("/releases/tag/")?;
    let plain = tag
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    (plain && !tag.is_empty()).then(|| tag.to_owned())
}

pub(crate) async fn fetch(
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
    fn the_latest_tag_is_read_from_the_release_page_github_redirects_to() {
        let page = "https://github.com/jgm/pandoc/releases/tag/3.8.3";
        assert_eq!(tag(page).as_deref(), Some("3.8.3"));
        assert_eq!(
            tag(&format!("{page}\ncurl: said more")).as_deref(),
            Some("3.8.3")
        );
        assert_eq!(tag("https://github.com/jgm/pandoc/releases/latest"), None);
        assert_eq!(tag("https://github.com/jgm/pandoc/releases/tag/"), None);
        assert_eq!(
            tag("https://github.com/jgm/pandoc/releases/tag/3.8?x=/y"),
            None
        );
    }
}
