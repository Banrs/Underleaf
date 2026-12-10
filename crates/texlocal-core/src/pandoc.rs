//! Pandoc, which is GPL-licensed, so run as a program and never linked or bundled: one installed already, or the
//! official release TeXLocal downloads into its own folder.

use std::path::{Path, PathBuf};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Serialize;
use tokio::process::Command;

use crate::error::CoreError;
use crate::messages;
use crate::packages::said;
use crate::process::{self, Processes};
use crate::release;
use crate::service::Service;
use crate::tex::executable;

const REPOSITORY: &str = "https://github.com/jgm/pandoc";
const UNFINISHED: &str = ".texlocal-pandoc-";
const PROBE: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PandocStatus {
    pub path: String,
    pub version: String,
}

/// Where TeXLocal keeps the Pandoc it downloads, outside any project.
fn own(state_dir: &Path) -> PathBuf {
    state_dir.join("pandoc")
}

/// The Pandoc that runs: the first from Pandoc 3 on in the TeX tools' path, which has the usual places, else
/// TeXLocal's own.
pub(crate) async fn found(service: &Service) -> Result<PandocStatus, CoreError> {
    let path_env = service.tool_paths().0;
    let dirs = std::env::split_paths(&path_env).chain([own(&service.state_dir).join("bin")]);
    let mut older = None;
    for pandoc in dirs.filter_map(|dir| executable(&dir, "pandoc")) {
        let mut probe = process::tool(&pandoc, &path_env);
        probe.arg("--version");
        let Ok((0, said, _)) = process::run(&service.processes, None, probe, Some(PROBE)).await
        else {
            continue;
        };
        // Its first line is `pandoc 3.1.3`.
        let version = said
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_owned();
        if version
            .split('.')
            .next()
            .and_then(|major| major.parse().ok())
            >= Some(3)
        {
            let path = pandoc.to_string_lossy().into_owned();
            return Ok(PandocStatus { path, version });
        }
        older.get_or_insert(version);
    }
    Err(CoreError::not_found(match older {
        Some(version) => messages::old_pandoc_installed(version),
        None => messages::no_pandoc(),
    }))
}

pub(crate) fn command(pandoc: &PandocStatus, path_env: &str) -> Command {
    process::tool(Path::new(&pandoc.path), path_env)
}

/// Runs Pandoc for at most two minutes, giving its exit code and what it said.
pub(crate) async fn run(
    processes: &Processes,
    owner: Option<u64>,
    command: Command,
) -> Result<(i32, String), CoreError> {
    match process::run(processes, owner, command, Some(TIMEOUT)).await? {
        (.., true) => Err(CoreError::unavailable(messages::pandoc_timed_out())),
        (code, said, false) => Ok((code, said)),
    }
}

pub(crate) fn failed(said: &str) -> CoreError {
    CoreError::internal(messages::pandoc_failed(self::said(said)))
}

/// Downloads the latest Pandoc into TeXLocal's own folder, over the one there before.
pub(crate) async fn install(service: &Service) -> Result<PandocStatus, CoreError> {
    static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = INSTALLING.lock().await;
    let target = own(&service.state_dir);
    let temp = release::beside(&target, UNFINISHED)?;
    let ending = ending(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| CoreError::internal(messages::no_download("Pandoc")))?;
    let (processes, path_env) = (&service.processes, service.tool_paths().0);
    let version = release::latest_tag(processes, "Pandoc", REPOSITORY, &path_env).await?;
    let archive = temp.path().join("download");
    let url = download(&version, ending);
    release::fetch(processes, "Pandoc", &url, &archive, &path_env).await?;
    release::extract(processes, "Pandoc", &archive, temp.path(), &path_env).await?;
    place(temp.path(), &target)?;
    found(service).await
}

/// How the name of the release's download for a system and processor ends.
fn ending(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("-arm64-macOS.zip"),
        ("macos", "x86_64") => Some("-x86_64-macOS.zip"),
        ("linux", "aarch64") => Some("-linux-arm64.tar.gz"),
        ("linux", "x86_64") => Some("-linux-amd64.tar.gz"),
        _ => None,
    }
}

/// Where a release's download is. Pandoc's tags are its versions, which its downloads are named after.
fn download(version: &str, ending: &str) -> String {
    format!("{REPOSITORY}/releases/download/{version}/pandoc-{version}{ending}")
}

/// Moves the folder a release unpacked to, the one with `bin/pandoc`, into place, so only a whole one is used.
fn place(unpacked: &Path, target: &Path) -> Result<(), CoreError> {
    let folders = std::fs::read_dir(unpacked)?.filter_map(Result::ok);
    let mut folders = folders.map(|entry| entry.path());
    let folder = folders.find(|folder| executable(&folder.join("bin"), "pandoc").is_some());
    let missing = || CoreError::internal(messages::unpack_failed("Pandoc", "it has no bin/pandoc"));
    let folder = folder.ok_or_else(missing)?;
    match std::fs::remove_dir_all(target) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    std::fs::rename(folder, target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn the_download_for_each_system_and_processor_is_named_from_the_version() {
        // The downloads of the release tagged 3.8.3.
        let names = [
            "pandoc-3.8.3-1-amd64.deb",
            "pandoc-3.8.3-arm64-macOS.pkg",
            "pandoc-3.8.3-arm64-macOS.zip",
            "pandoc-3.8.3-linux-amd64.tar.gz",
            "pandoc-3.8.3-linux-arm64.tar.gz",
            "pandoc-3.8.3-windows-x86_64.msi",
            "pandoc-3.8.3-x86_64-macOS.pkg",
            "pandoc-3.8.3-x86_64-macOS.zip",
        ];
        let chosen = |os, arch| {
            let url = download("3.8.3", ending(os, arch)?);
            let name =
                url.strip_prefix("https://github.com/jgm/pandoc/releases/download/3.8.3/")?;
            names.iter().position(|known| *known == name)
        };
        assert_eq!(chosen("macos", "aarch64"), Some(2));
        assert_eq!(chosen("macos", "x86_64"), Some(7));
        assert_eq!(chosen("linux", "x86_64"), Some(3));
        assert_eq!(chosen("linux", "aarch64"), Some(4));
        assert_eq!(chosen("windows", "x86_64"), None);
    }

    fn service() -> (tempfile::TempDir, Service) {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path().join("data"), dir.path().join("state"), None);
        (dir, service)
    }

    fn fake(dir: &Path, version: &str) {
        std::fs::create_dir_all(dir).unwrap();
        let script = format!("#!/bin/sh\necho pandoc {version}\n");
        std::fs::write(dir.join("pandoc"), script).unwrap();
        std::fs::set_permissions(dir.join("pandoc"), PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn a_pandoc_before_3_is_passed_over_for_a_later_one_and_texlocals_own_comes_last() {
        let (dir, service) = service();
        let old = dir.path().join("old");
        fake(&old, "2.19.2");
        fake(&own(&service.state_dir).join("bin"), "3.8.3");
        crate::settings::AppSettings::update(&service.state_dir, |app| app.tex_dir = Some(old))
            .unwrap();
        let found = found(&service).await.unwrap();
        assert_ne!(found.version, "2.19.2");
        assert!(found.version.starts_with('3'), "{found:?}");
    }

    #[tokio::test]
    #[ignore = "downloads Pandoc from GitHub"]
    async fn pandoc_is_downloaded_into_texlocals_own_folder() {
        let (_dir, service) = service();
        install(&service).await.unwrap();
        assert!(executable(&own(&service.state_dir).join("bin"), "pandoc").is_some());
    }

    #[tokio::test]
    async fn an_unpacked_release_replaces_the_pandoc_there_and_a_broken_one_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        fake(&dir.path().join("made/pandoc-3.8.3/bin"), "3.8.3");
        let archive = dir.path().join("pandoc.tar.gz");
        let tarred = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(dir.path().join("made"))
            .arg("pandoc-3.8.3")
            .status();
        assert!(tarred.unwrap().success());
        let target = dir.path().join("state/pandoc");
        std::fs::create_dir_all(target.join("bin")).unwrap();
        std::fs::write(target.join("bin/pandoc"), "old").unwrap();

        let processes = Processes::default();
        let temp = release::beside(&target, UNFINISHED).unwrap();
        release::extract(&processes, "Pandoc", &archive, temp.path(), "/usr/bin:/bin")
            .await
            .unwrap();
        let empty = tempfile::tempdir().unwrap();
        assert!(place(empty.path(), &target).is_err());
        assert_eq!(
            std::fs::read_to_string(target.join("bin/pandoc")).unwrap(),
            "old"
        );
        place(temp.path(), &target).unwrap();
        let installed = std::fs::read_to_string(target.join("bin/pandoc")).unwrap();
        assert!(installed.contains("3.8.3"));
    }
}
