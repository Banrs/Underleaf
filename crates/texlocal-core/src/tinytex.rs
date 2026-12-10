use std::path::{Path, PathBuf};

use crate::error::CoreError;
use crate::packages::{checked, run};
use crate::process::{self, Processes};
use crate::tex::{executable, join_path};
use crate::{messages, release};

const RELEASE: &str = "https://api.github.com/repos/rstudio/tinytex-releases/releases/latest";
const UNFINISHED: &str = ".texlocal-tinytex-";
const BUNDLE: (&str, &str) = ("TinyTeX-1-darwin-", ".tar.xz");

pub(crate) fn root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/TinyTeX"))
}

pub(crate) fn bin(root: &Path) -> PathBuf {
    root.join("bin/universal-darwin")
}

pub(crate) async fn install(processes: &Processes, path_env: &str) -> Result<(), CoreError> {
    let root = root().ok_or_else(|| CoreError::internal(messages::no_home()))?;
    install_into(processes, &root, path_env).await
}

async fn install_into(processes: &Processes, root: &Path, path_env: &str) -> Result<(), CoreError> {
    static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = INSTALLING.lock().await;
    if root.exists() {
        return Err(CoreError::conflict(messages::tinytex_there(root.display())));
    }
    let temp = release::beside(root, UNFINISHED)?;
    release::unpack(processes, "TinyTeX", RELEASE, BUNDLE, temp.path(), path_env).await?;
    let name = root.file_name().expect("TinyTeX's folder has a name");
    let unpacked = temp.path().join(name);
    tlmgr(processes, &unpacked, path_env, &["update", "--self"]).await?;
    let packages = ["install", "beamer", "makeindex"];
    tlmgr(processes, &unpacked, path_env, &packages).await?;
    std::fs::rename(&unpacked, root)?;
    let postaction = ["postaction", "install", "script", "xetex"];
    let done = tlmgr(processes, root, path_env, &postaction).await;
    if done.is_err() {
        let _ = std::fs::rename(root, &unpacked);
    }
    done
}

async fn tlmgr(
    processes: &Processes,
    root: &Path,
    path_env: &str,
    args: &[&str],
) -> Result<(), CoreError> {
    let path = join_path(std::iter::once(bin(root)).chain(std::env::split_paths(path_env)));
    let tlmgr = executable(&bin(root), "tlmgr")
        .ok_or_else(|| CoreError::internal(messages::no_tinytex_tlmgr()))?;
    let mut command = process::tool(&tlmgr, &path);
    command.args(args);
    checked(run(processes, None, command).await?).map(drop)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_missing_bundled_tlmgr_does_not_run_one_from_path() {
        let root = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", root.path().join("tlmgr")).unwrap();
        let processes = super::Processes::default();
        let path = root.path().to_str().unwrap();
        let refused = super::tlmgr(&processes, root.path(), path, &["update", "--self"])
            .await
            .unwrap_err();
        assert_eq!(refused.message, super::messages::no_tinytex_tlmgr());
    }

    #[tokio::test]
    async fn tinytex_is_not_installed_over_a_folder_already_there() {
        let root = tempfile::tempdir().unwrap();
        let processes = super::Processes::default();
        let refused = super::install_into(&processes, root.path(), "")
            .await
            .unwrap_err();
        assert_eq!(refused.kind, crate::ErrorKind::Conflict);
        assert!(root.path().is_dir());
    }
}
