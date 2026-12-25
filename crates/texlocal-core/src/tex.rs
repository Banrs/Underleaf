use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::syntax::Installed;

use crate::process::{self, Processes};
use crate::settings::AppSettings;
use crate::stamp::Kept;
use crate::{sys, tinytex};

const TEX_DIRS: [&str; 3] = ["/Library/TeX/texbin", "/usr/local/bin", "/opt/homebrew/bin"];
const TEXLIVE: &str = "/usr/local/texlive";

fn children(dir: impl AsRef<Path>) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
}

fn texlive_bins() -> impl Iterator<Item = PathBuf> {
    let mut years: Vec<_> = children(TEXLIVE)
        .filter(|year| {
            year.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.len() == 4 && name.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|year| year.join("bin"))
        .collect();
    years.sort_unstable_by(|a, b| b.cmp(a));
    years.into_iter().flat_map(children)
}

pub(crate) fn tool_paths(app: &AppSettings, helpers: Option<&PathBuf>) -> (String, String) {
    let user = std::env::var_os("PATH").unwrap_or_default();
    let tex = join_path(
        app.tex_dir
            .iter()
            .cloned()
            .chain(absolute_dirs(&user))
            .chain(TEX_DIRS.map(PathBuf::from))
            .chain(tinytex::root().map(|root| tinytex::bin(&root)))
            .chain(texlive_bins()),
    );
    // Only a TeXpresso built with the app's patch works; one on PATH or from Homebrew is upstream's viewer.
    let texpresso = join_path(app.texpresso_dir.iter().chain(helpers).cloned());
    (tex, texpresso)
}

pub(crate) fn join_path(dirs: impl IntoIterator<Item = PathBuf>) -> String {
    let dirs = dirs
        .into_iter()
        .filter(|dir| std::env::join_paths([dir]).is_ok());
    std::env::join_paths(dirs)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn absolute_dirs(path: &OsStr) -> impl Iterator<Item = PathBuf> + '_ {
    std::env::split_paths(path).filter(|dir| dir.is_absolute())
}

pub(crate) fn executable(dir: &Path, name: &str) -> Option<PathBuf> {
    let runs = |path: &PathBuf| {
        std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && sys::is_executable(&meta))
    };
    Some(dir.join(name)).filter(runs)
}

pub(crate) fn find_tool(program: &str, path_env: &str) -> Option<PathBuf> {
    absolute_dirs(OsStr::new(path_env)).find_map(|dir| executable(&dir, program))
}

pub(crate) fn bin_dir(dir: &Path, program: &str) -> Option<PathBuf> {
    let bin = dir.join("bin");
    [dir.to_path_buf(), bin.clone()]
        .into_iter()
        .chain(children(bin))
        .find(|c| c.is_absolute() && executable(c, program).is_some())
}

static LATEXMK_VERSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Version (\d[\w.]*)").unwrap());

#[derive(Clone, Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TexStatus {
    pub available: bool,
    pub latexmk_version: Option<String>,
    pub tex_dir: Option<String>,
    pub found: Option<String>,
    pub texpresso: Option<String>,
    pub texpresso_dir: Option<String>,
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) async fn tex_available(processes: &Processes, path_env: &str) -> TexStatus {
    let Ok(mut latexmk) = process::command("latexmk", None, path_env) else {
        return TexStatus::default();
    };
    latexmk.arg("-version");
    let probe = process::run(processes, None, latexmk, Some(PROBE_TIMEOUT));
    let Ok((0, stdout, _)) = probe.await else {
        return TexStatus::default();
    };
    TexStatus {
        available: true,
        latexmk_version: LATEXMK_VERSION
            .captures(&stdout)
            .map(|found| found[1].to_owned()),
        found: find_tool("latexmk", path_env)
            .and_then(|latexmk| Some(latexmk.parent()?.to_string_lossy().into_owned())),
        ..TexStatus::default()
    }
}

pub(crate) fn installed(path_env: &str) -> Arc<Installed> {
    static READ: Kept<Installed> = Kept::holding(4);
    let ls_r = find_tool("latexmk", path_env).and_then(|latexmk| ls_r_above(&latexmk));
    let installed = ls_r.and_then(|ls_r| READ.get(&ls_r, read_installed).ok());
    installed.unwrap_or_default()
}

fn ls_r_above(program: &Path) -> Option<PathBuf> {
    let program = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    let mut found = program
        .ancestors()
        .map(|dir| dir.join("texmf-dist").join("ls-R"));
    found.find(|ls_r| ls_r.is_file())
}

fn read_installed(ls_r: &Path) -> std::io::Result<Installed> {
    std::fs::read(ls_r).map(|bytes| Installed::from_ls_r(&crate::lossy_string(bytes)))
}
