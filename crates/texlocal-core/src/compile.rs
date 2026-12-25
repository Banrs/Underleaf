use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::logparse::{
    self, LogItem, Severity, latexmk_errors, parse_blg, parse_log, point_to_shell_escape,
};
use tokio::process::Child;

use crate::error::CoreError;
use crate::messages;
use crate::paths::{Project, safe_rel_file};
use crate::process::{self, Processes, Tree, drive};
use crate::projects::remove_links;
use crate::settings::{Engine, StoredSettings, granted, read_settings};
use crate::stamp::Stamp;
use crate::sys;

const COMPILE_TIMEOUT: Duration = Duration::from_secs(180);
const LOG_TAIL: usize = 200_000;
const LOG_READ_MAX: u64 = 16 * 1024 * 1024;
const STAMPED: [&str; 4] = ["log", "pdf", "blg", "aux"];
const GLOSSARY_RULES: &str = "\
    sub tl_rule { my ($from, $to) = @_; \
        add_cus_dep($from, $to, 0, 'tl_'.$to) unless grep { /^$from $to / } @cus_dep_list } \
    sub tl_gls { my ($name, $dir) = fileparse($_[0]); system('makeglossaries', '-d', $dir, $name) } \
    sub tl_acr { tl_gls(@_) } \
    sub tl_nls { system('makeindex', '-s', 'nomencl.ist', '-t', $_[0].'.nlg', \
        '-o', $_[0].'.nls', $_[0].'.nlo') } \
    sub tl_glstex { my ($name, $dir) = fileparse($_[0]); \
        my $failed = system('bib2gls', '--group', $_[0]); \
        rename($name.'.glstex', $_[0].'.glstex') if $dir; \
        if (open(my $log, $_[0].'.glg')) { while (my $line = readline($log)) { \
            rdb_ensure_file($rule, $1) if $line =~ /^Reading (.*\\.bib)\\s$/ } } \
        $failed } \
    tl_rule('glo', 'gls'); tl_rule('acn', 'acr'); tl_rule('nlo', 'nls'); tl_rule('aux', 'glstex');";

#[derive(Debug, Default, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CompileResult {
    pub ok: bool,
    pub stopped: bool,
    pub duration_ms: u64,
    pub pdf: Option<String>,
    #[serde(skip)]
    pub pdf_changed: bool,
    #[serde(skip)]
    pub errors: Vec<LogItem>,
    #[serde(skip)]
    pub warnings: Vec<LogItem>,
    pub bad_boxes: Vec<LogItem>,
    #[serde(skip)]
    pub log: String,
    #[serde(skip)]
    pub made: Made,
}

/// What an engine's log says of what it made.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Made {
    /// The pages of the PDF, where the log says the output was written.
    pub pages: Option<u32>,
    /// The release of LaTeX that ran, as `2025-11-01`.
    pub latex: Option<String>,
}

impl Made {
    fn read(log: &str) -> Self {
        Self {
            pages: logparse::pages(log),
            latex: logparse::latex_release(log),
        }
    }

    /// What the log beside the PDF an earlier build left says, for a project whose PDF is shown before it is built
    /// again.
    pub(crate) fn left(project: &Project) -> Self {
        let log = read_settings(&project.settings).output(&project.build, "log");
        let log = log.ok().and_then(|log| std::fs::File::open(log).ok());
        let log = log.and_then(|log| read_tail(log, LOG_READ_MAX).ok());
        log.map_or_else(Self::default, |log| Self::read(&crate::lossy_string(log)))
    }
}

#[derive(PartialEq)]
enum End {
    Exited(i32),
    TimedOut,
    Stopped,
    Unstarted,
}

struct CompileRun {
    main_rel: String,
    pdf: PathBuf,
    before: HashMap<&'static str, Stamp>,
    request_started: Instant,
}

pub struct Started {
    run: CompileRun,
    spawned: std::io::Result<(Child, Tree)>,
}

impl CompileRun {
    fn output(&self, ext: &str) -> PathBuf {
        self.pdf.with_extension(ext)
    }

    fn wrote(&self, ext: &str) -> bool {
        Stamp::at(&self.output(ext)).is_ok_and(|now| self.before.get(ext) != Some(&now))
    }

    fn read(&self, ext: &str, allow_existing: bool) -> Option<String> {
        (allow_existing || self.wrote(ext))
            .then(|| read_tail(std::fs::File::open(self.output(ext)).ok()?, LOG_READ_MAX).ok())
            .flatten()
            .map(crate::lossy_string)
    }

    fn discard_cut_short(&self) {
        for ext in ["aux", "pdf"] {
            if self.wrote(ext) {
                let _ = std::fs::remove_file(self.output(ext));
            }
        }
    }
}

impl Started {
    pub fn tree(&self) -> Tree {
        let spawned = self.spawned.as_ref().ok();
        spawned.map(|(_, tree)| tree.clone()).unwrap_or_default()
    }
}

pub fn clean(build: &Path) -> Result<(), CoreError> {
    match std::fs::remove_dir_all(build) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub fn start(
    processes: &Processes,
    project: &Project,
    path_env: &str,
) -> Result<Started, CoreError> {
    let (settings, trusted) = (read_settings(&project.settings), granted(project));
    let (root, build) = (&project.root, &project.build);
    remove_links(build)?;
    start_in(processes, None, root, build, &settings, trusted, path_env)
}

/// Starts latexmk on the main file `settings` name in `root`, building into `build`, with shell escape only if
/// `trusted`.
pub(crate) fn start_in(
    processes: &Processes,
    owner: Option<u64>,
    root: &Path,
    build: &Path,
    settings: &StoredSettings,
    trusted: bool,
    path_env: &str,
) -> Result<Started, CoreError> {
    let request_started = Instant::now();
    let main_rel = safe_rel_file(&settings.main_file)?;
    if !shell_safe(&main_rel) {
        return Err(CoreError::bad_request(messages::main_file_shell_name(
            main_rel,
        )));
    }
    if !root.join(&main_rel).exists() {
        return Err(CoreError::bad_request(messages::main_file_missing(
            main_rel,
        )));
    }
    let pdf = settings.output(build, "pdf")?;
    let before = STAMPED
        .into_iter()
        .filter_map(|ext| Some((ext, Stamp::at(&pdf.with_extension(ext)).ok()?)));
    let run = CompileRun {
        before: before.collect(),
        main_rel,
        pdf,
        request_started,
    };
    let command = process::command("latexmk", Some(root), path_env).map(|mut command| {
        if trusted {
            command.arg("-shell-escape");
        } else {
            command.arg("-norc");
            if let Some(rc) = sys::latexmkrc(|key| std::env::var_os(key)) {
                command.arg("-r").arg(rc);
            }
        }
        command.args([
            match settings.engine {
                Engine::Pdflatex => "-pdf",
                Engine::Xelatex => "-xelatex",
                Engine::Lualatex => "-lualatex",
            },
            "-interaction=batchmode",
            "-file-line-error",
            "-synctex=-1",
            if settings.stop_on_first_error {
                "-halt-on-error"
            } else {
                "-f"
            },
        ]);
        command.arg("-e").arg(GLOSSARY_RULES);
        for option in ["-outdir=", "-auxdir="] {
            let mut arg = OsString::from(option);
            arg.push(build);
            command.arg(arg);
        }
        command.arg(format!("./{}", run.main_rel));
        command
    });
    let spawned = command.and_then(|mut command| processes.spawn(owner, &mut command));
    Ok(Started { run, spawned })
}

pub async fn wait(
    processes: &Processes,
    started: Started,
    auto: bool,
) -> Result<CompileResult, CoreError> {
    let Started { run, spawned } = started;
    let (end, output) = match spawned {
        Err(err) => (End::Unstarted, err.to_string()),
        Ok((mut child, tree)) => {
            let (code, output, timed_out) =
                drive(&mut child, &tree, auto.then_some(COMPILE_TIMEOUT)).await;
            let end = if timed_out {
                End::TimedOut
            } else if tree.killed() {
                End::Stopped
            } else {
                End::Exited(code)
            };
            (end, output)
        }
    };
    let end = if processes.quit() { End::Stopped } else { end };
    let ok = end == End::Exited(0) && run.pdf.exists();
    if !ok {
        let _ = std::fs::remove_file(run.output("fdb_latexmk"));
    }
    tokio::task::spawn_blocking(move || finish(&run, &end, ok, output))
        .await
        .map_err(|err| CoreError::internal(messages::unexpected(err)))
}

fn finish(run: &CompileRun, end: &End, ok: bool, output: String) -> CompileResult {
    if matches!(end, End::Stopped | End::TimedOut) {
        run.discard_cut_short();
    }
    let unchanged = ok && !run.wrote("pdf") && !run.wrote("log");
    let engine_log = run.read("log", unchanged);
    let tex_log = engine_log.as_deref().unwrap_or(&output);
    let (mut items, bad_boxes) = parse_log(tex_log, &run.main_rel);
    if let Some(blg) = run.read("blg", unchanged) {
        items.extend(parse_blg(&blg));
    }
    let (mut errors, warnings): (Vec<_>, Vec<_>) = items
        .into_iter()
        .partition(|item| item.kind == Severity::Error);
    if !ok {
        point_to_shell_escape(&mut errors, tex_log);
    }

    let wrote_pdf = matches!(end, End::Exited(_)) && run.wrote("pdf");
    match end {
        End::TimedOut => errors.push(LogItem::error(messages::timed_out(
            COMPILE_TIMEOUT.as_secs() / 60,
        ))),
        End::Unstarted => {
            errors = vec![LogItem::error(messages::latexmk_unstarted(&output))];
        }
        &End::Exited(code) if !ok && errors.is_empty() => {
            errors = latexmk_errors(&output);
            if errors.is_empty() {
                errors.push(LogItem::error(match code {
                    0 => messages::no_pdf_made(),
                    code => messages::latexmk_failed(code),
                }));
            }
        }
        _ => {}
    }
    let made = Made::read(tex_log);
    let log = joined_log(engine_log.as_deref(), output);
    CompileResult {
        ok,
        stopped: *end == End::Stopped,
        duration_ms: run.request_started.elapsed().as_millis() as u64,
        pdf: (ok || wrote_pdf).then(|| run.pdf.to_string_lossy().into_owned()),
        pdf_changed: wrote_pdf,
        errors,
        warnings,
        bad_boxes,
        log,
        made,
    }
}

fn joined_log(engine_log: Option<&str>, output: String) -> String {
    let log = match engine_log {
        Some(engine_log) => format!("{}\n\n{output}", crate::tail(engine_log, LOG_TAIL)),
        None => output,
    };
    crate::tail(&log, LOG_TAIL).to_owned()
}

fn read_tail(mut file: std::fs::File, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let len = file.metadata()?.len();
    let cut = len > max;
    file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut bytes = Vec::with_capacity(len.min(max) as usize);
    file.take(max).read_to_end(&mut bytes)?;
    if cut {
        let start = bytes.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        bytes.drain(..start);
    }
    Ok(bytes)
}

/// latexmk runs the engine through /bin/sh with the file's name in double quotes, where these characters still act.
fn shell_safe(main_rel: &str) -> bool {
    !main_rel.contains(['`', '$', '"', '\\'])
}

#[cfg(test)]
mod tests {
    use super::shell_safe;

    #[test]
    fn a_main_file_the_shell_would_read_is_refused() {
        for name in ["x`touch y`.tex", "$(touch y).tex", "a\"b.tex", "a\\b.tex"] {
            assert!(!shell_safe(name), "{name}");
        }
        assert!(shell_safe("chapters/intro 1 (draft) & notes's.tex"));
    }
}
