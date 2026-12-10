//! A PDF of what changed since a version, marked up by `latexdiff`.

use std::fs;
use std::path::Path;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::logparse::{Fix, LogItem};

use crate::error::CoreError;
use crate::packages::said;
use crate::paths::{Project, safe_path, safe_rel_file};
use crate::projects::walk;
use crate::service::Service;
use crate::settings::{granted, read_settings};
use crate::tex::find_tool;
use crate::zipexport::{left_out, persist};
use crate::{atomic, compile, messages, process};

const LATEXDIFF_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChangesMade {
    pub written: bool,
    // Why the PDF wasn't written, the first in words for a person, each with a fix where TeXLocal has one.
    pub issues: Vec<LogItem>,
}

/// Marks up what changed from `old`, a version's files, to the project's files now with `latexdiff`, builds the
/// marked-up copy as the project is built, and moves its PDF to `to`, over a file there only if `replace`.
pub(crate) async fn pdf(
    service: &Service,
    owner: u64,
    project: &Project,
    old: Vec<(String, Vec<u8>)>,
    to: &Path,
    replace: bool,
) -> Result<ChangesMade, CoreError> {
    let path_env = service.tool_paths().0;
    let Some(latexdiff) = find_tool("latexdiff", &path_env) else {
        return Ok(not_written(vec![no_latexdiff()]));
    };
    let mut settings = read_settings(&project.settings);
    let main = safe_rel_file(&settings.main_file)?;
    let folder = to.parent().unwrap_or(Path::new("."));
    let (_, temp) = atomic::create_temp(folder).map_err(CoreError::at(to))?;
    let work = tempfile::tempdir()?;
    let (before, now) = (work.path().join("before"), work.path().join("now"));
    let set_out = {
        let (project, before, now) = (project.clone(), before.clone(), now.clone());
        tokio::task::spawn_blocking(move || set_out(&project, old, &before, &now))
    };
    set_out
        .await
        .map_err(|err| CoreError::internal(messages::unexpected(err)))??;
    if !before.join(&main).is_file() {
        let missing = messages::version_without_main(&main);
        return Err(CoreError::not_found(missing));
    }
    let marked = fresh(&now, &main);
    let mut command = process::tool(&latexdiff, &path_env);
    command
        .arg("--flatten")
        .args([before.join(&main), now.join(&main)]);
    command.stdout(fs::File::create(now.join(&marked))?);
    let processes = &service.processes;
    match process::run(processes, Some(owner), command, Some(LATEXDIFF_TIMEOUT)).await? {
        (.., true) => return Err(CoreError::unavailable(messages::latexdiff_timed_out())),
        (0, ..) => {}
        (_, output, _) => {
            let failed = messages::latexdiff_failed(said(&output));
            return Err(CoreError::internal(failed));
        }
    }
    settings.main_file = marked;
    let (build, trusted, owner) = (work.path().join("build"), granted(project), Some(owner));
    let started = compile::start_in(
        processes, owner, &now, &build, &settings, trusted, &path_env,
    )?;
    let built = compile::wait(processes, started, false).await?;
    let Some(pdf) = built.pdf.filter(|_| built.ok) else {
        let mut issues = vec![LogItem::error(messages::changes_not_compiled())];
        for mut error in built.errors {
            (error.file, error.line) = (None, None);
            issues.push(error);
        }
        return Ok(not_written(issues));
    };
    fs::copy(pdf, &temp)?;
    persist(temp, to, replace)?;
    Ok(ChangesMade {
        written: true,
        issues: Vec::new(),
    })
}

fn not_written(issues: Vec<LogItem>) -> ChangesMade {
    ChangesMade {
        written: false,
        issues,
    }
}

/// That `latexdiff` isn't installed, with TeX Live's package that has it to install.
fn no_latexdiff() -> LogItem {
    let mut missing = LogItem::error(messages::no_latexdiff());
    missing.fix = Some(Fix::Install("latexdiff.pl".into()));
    missing
}

/// Writes the version's files in `before` and copies the project's, as an export chooses them, to `now`.
fn set_out(
    project: &Project,
    old: Vec<(String, Vec<u8>)>,
    before: &Path,
    now: &Path,
) -> Result<(), CoreError> {
    fs::create_dir_all(before)?;
    for (rel, bytes) in old {
        let path = safe_path(before, &rel)?;
        fs::create_dir_all(path.parent().unwrap_or(before))?;
        fs::write(path, bytes)?;
    }
    fs::create_dir_all(now)?;
    walk(
        &project.root,
        &|rel| !left_out(project, rel),
        true,
        &mut |entry| {
            let path = now.join(&entry.rel);
            match entry.dir {
                true => fs::create_dir_all(path)?,
                false => drop(fs::copy(&entry.path, path)?),
            }
            Ok(true)
        },
    )
}

/// A name beside the main file that no file of the project has.
fn fresh(root: &Path, main: &str) -> String {
    let base = Path::new(main).with_extension("");
    let base = base.to_string_lossy();
    let names = (1..).map(|n| match n {
        1 => format!("{base}-changes.tex"),
        n => format!("{base}-changes-{n}.tex"),
    });
    names
        .into_iter()
        .find(|name| !root.join(name).exists())
        .expect("a number is free")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marked_up_copy_is_named_beside_the_main_file_after_any_file_there() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("paper")).unwrap();
        fs::write(root.path().join("paper/main-changes.tex"), "").unwrap();
        assert_eq!(fresh(root.path(), "main.tex"), "main-changes.tex");
        assert_eq!(
            fresh(root.path(), "paper/main.tex"),
            "paper/main-changes-2.tex"
        );
    }

    #[test]
    fn a_version_and_the_project_now_are_set_out_without_the_build_or_the_settings() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        for (rel, text) in [
            ("main.tex", "now"),
            ("fig/a.png", "png"),
            ("build/main.pdf", "pdf"),
        ] {
            fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            fs::write(root.join(rel), text).unwrap();
        }
        fs::write(root.join(crate::SETTINGS_FILE), "{}").unwrap();
        let project = Project {
            root: root.to_owned(),
            settings: root.join(crate::SETTINGS_FILE),
            ui: root.join("ui.json"),
            build: root.join("build"),
            history: root.join(".texlocal-history"),
        };
        let work = tempfile::tempdir().unwrap();
        let (before, now) = (work.path().join("before"), work.path().join("now"));
        let old = vec![("ch/one.tex".to_owned(), b"then".to_vec())];
        set_out(&project, old, &before, &now).unwrap();
        assert_eq!(
            fs::read_to_string(before.join("ch/one.tex")).unwrap(),
            "then"
        );
        assert_eq!(fs::read_to_string(now.join("main.tex")).unwrap(), "now");
        assert!(now.join("fig/a.png").is_file());
        assert!(!now.join("build").exists() && !now.join(crate::SETTINGS_FILE).exists());
    }
}
