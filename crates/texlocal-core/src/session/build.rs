use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::logparse::{Fix, LogItem, Severity};
use texlocal_latex::message::Message;
use texlocal_latex::project::Limit;
use texlocal_latex::syntax::TextRange;

use super::actor::{Actor, Core, Later, Timer};
use super::agent::{
    AgentFix, AgentIssue, AgentIssueFrom, AgentIssueKind, AgentIssues, BuildSummary, LastBuild,
};
use super::documents::Docs;
use super::state::SessionSection;
use super::{Document, Msg, Pending};
use crate::CoreError;
use crate::compile::{self, CompileResult, Made, Started};
use crate::events::{BuildFinished, Event};
use crate::messages;
use crate::paths::{Project, disk_spelling};
use crate::process::Tree;
use crate::service::Service;
use crate::synctex;

pub(crate) type Fut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub(crate) type Compiling = (Tree, Fut<Result<CompileResult, CoreError>>);

pub trait Compiler: Send + Sync {
    fn compile(&self, project: Project, auto: bool) -> Compiling;
    fn clean(&self, build: PathBuf) -> Fut<Result<(), CoreError>>;
}

impl Compiler for Arc<Service> {
    fn compile(&self, project: Project, auto: bool) -> Compiling {
        let started = compile::start(&self.processes, &project, &self.tool_paths().0);
        let tree = started.as_ref().map(Started::tree).unwrap_or_default();
        let service = Self::clone(self);
        let build = async move { compile::wait(&service.processes, started?, auto).await };
        (tree, Box::pin(build))
    }

    fn clean(&self, build: PathBuf) -> Fut<Result<(), CoreError>> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || compile::clean(&build))
                .await
                .map_err(|err| CoreError::internal(messages::unexpected(err)))?
        })
    }
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BuildState {
    compiling: bool,
    auto: bool,
    outdated: bool,
    result: Option<CompileResult>,
    // The pages of the PDF the last build made, as the engine's log counts them.
    pages: Option<u32>,
    // The project's page limit beside `pages`, when a limit is set and the pages are known.
    page_limit: Option<Limit>,
    issues: Vec<LogItem>,
    lines: BTreeMap<String, Vec<IssueLine>>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct IssueLine {
    line: u32,
    error: bool,
    message: Message,
    short: Message,
    compact: Option<Message>,
    tokens: Vec<TextRange>,
    others: Vec<Message>,
    index: Option<usize>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct ShownPdf {
    path: Option<String>,
    version: u64,
    live: bool,
}

#[derive(Default)]
pub(crate) struct Shown {
    pub built: Option<String>,
    pub version: u64,
    pub live: Option<PathBuf>,
    pub synctex: synctex::Parsed,
}

impl Core {
    pub fn publish_pdf(&mut self) {
        let shown = ShownPdf {
            path: self.pdf.built.clone(),
            version: self.pdf.version,
            live: self.pdf.live.is_some(),
        };
        self.publish(SessionSection::ShownPdf(shown));
    }
}

pub(crate) struct Built(Option<String>, BuildFinished);

#[derive(Default)]
pub(crate) struct Builds {
    /// Counts each change to the project's text, which builds and checks are dated by.
    pub clock: u64,
    edited_at: HashMap<String, u64>,
    compiling: bool,
    superseded: bool,
    compile: Tree,
    queued: Option<bool>,
    auto: bool,
    built: u64,
    pub waiting_for_tex: bool,
    outdated: bool,
    result: Option<CompileResult>,
    /// What the log beside the built PDF says of it. The LaTeX release stays known once a log has named it.
    made: Made,
    result_edits: u64,
    checks: Vec<LogItem>,
    checked: u64,
    marked: BTreeSet<String>,
    cleaners: Vec<Pending<()>>,
    cleaning: bool,
    /// Agents waiting for the build they asked for, answered once no build is running or queued.
    pub waiting: Vec<Pending<AgentIssues>>,
}

impl Builds {
    pub fn busy(&self) -> bool {
        self.compiling || self.cleaning
    }

    /// Takes the page count and the LaTeX release from the log beside the PDF an earlier build left.
    pub fn read_left(&mut self, cx: &Core) {
        let left = match cx.pdf.built {
            Some(_) => Made::left(&cx.project),
            None => Made::default(),
        };
        self.made(left);
    }

    fn made(&mut self, made: Made) {
        self.made.pages = made.pages;
        self.made.latex = made.latex.or(self.made.latex.take());
    }

    /// The release of the LaTeX the project was last built with, once a build's log has named it.
    pub fn latex(&self) -> Option<&str> {
        self.made.latex.as_deref()
    }

    fn page_limit(&self, cx: &Core) -> Option<Limit> {
        let limit = cx.limits.pages?;
        Some(Limit::of(limit, self.made.pages? as usize))
    }

    pub fn bad_boxes(&self) -> &[LogItem] {
        self.result.as_ref().map_or(&[], |result| &result.bad_boxes)
    }

    fn built(&self) -> impl Iterator<Item = &LogItem> {
        let result = self.result.iter();
        result.flat_map(|result| result.errors.iter().chain(&result.warnings))
    }

    fn waits(&mut self, cx: &Core, auto: bool) -> bool {
        if auto && !*cx.service.tex_found.borrow() {
            self.waiting_for_tex = true;
        } else if self.busy() {
            self.queued = Some(self.queued.unwrap_or(true) && auto);
        } else {
            return false;
        }
        true
    }

    pub fn start(&mut self, cx: &mut Core, docs: &Docs, auto: bool) {
        (self.compiling, self.auto) = (true, auto);
        self.superseded = false;
        self.built = self.clock;
        self.publish(cx, docs);
        let (compile, build) = cx.compiler.compile(cx.project.clone(), auto);
        let tx = cx.tx.clone();
        self.compile = compile;
        tokio::spawn(async move {
            let _ = tx.send(Msg::BuildDone(build.await));
        });
    }

    pub fn stop(&mut self) {
        self.queued = None;
        self.compile.kill();
    }

    pub fn tex_found(&mut self, cx: &mut Core) {
        self.waiting_for_tex = false;
        if cx.auto_compile {
            cx.later.push_back(Later::Compile(true));
        }
    }

    pub fn done(
        &mut self,
        cx: &mut Core,
        result: Result<CompileResult, CoreError>,
    ) -> (Option<bool>, Built) {
        let mut result = result.unwrap_or_else(|err| CompileResult {
            errors: vec![LogItem::error(err.message)],
            ..CompileResult::default()
        });
        let before = self.result.as_ref().map_or(0, |result| result.errors.len());
        let auto = self.auto;
        let announce =
            !self.superseded && !result.stopped && (!auto || result.errors.len() != before);
        let log = (!self.superseded).then(|| std::mem::take(&mut result.log));
        if !self.superseded {
            let mut spelt: HashMap<String, String> = HashMap::new();
            let items = result.errors.iter_mut().chain(&mut result.warnings);
            let files = items
                .chain(&mut result.bad_boxes)
                .filter_map(|item| item.file.as_mut());
            for file in files {
                let disk = || disk_spelling(&cx.project.root, file).unwrap_or_else(|| file.clone());
                *file = spelt.entry(file.clone()).or_insert_with(disk).clone();
            }
            if let Some(pdf) = &result.pdf {
                if result.pdf_changed {
                    cx.pdf.synctex.warm_built(pdf.into());
                }
                cx.pdf.built = Some(pdf.clone());
                cx.pdf.version += u64::from(result.pdf_changed);
                self.outdated = self.clock != self.built;
                self.made(std::mem::take(&mut result.made));
            } else {
                cx.pdf.built = built_pdf(&cx.project);
                // A build that made no PDF leaves the one before it shown, with the pages it had.
                let pages = self.made.pages.filter(|_| cx.pdf.built.is_some());
                let latex = result.made.latex.take();
                self.made(Made { pages, latex });
            }
            (self.result, self.result_edits) = (Some(result), self.built);
        }
        self.compiling = false;
        if !self.cleaners.is_empty() {
            self.start_clean(cx);
        }
        let built = Built(log, BuildFinished { auto, announce });
        (self.queued.take(), built)
    }

    pub fn announce(&mut self, cx: &mut Core, docs: &Docs, Built(log, finished): Built) {
        self.publish(cx, docs);
        if let Some(log) = log {
            cx.publish(SessionSection::BuildLog(log));
        }
        cx.publish_pdf();
        cx.emit(Event::BuildFinished(finished));
    }

    pub fn publish(&mut self, cx: &mut Core, docs: &Docs) {
        let covered = self.covered();
        let checks = self.checks.iter().filter(|check| !covered(check));
        let listed: Vec<LogItem> = self.built().chain(checks).cloned().collect();
        let mut first = HashMap::new();
        for (index, issue) in listed.iter().enumerate() {
            first.entry(place(issue)).or_insert(index);
        }
        let lines = docs.iter().filter_map(|(path, doc)| {
            let edits = self.edited_at.get(path).copied().unwrap_or(0);
            let shown = edits <= self.result_edits;
            let built = self.built().filter(|_| shown);
            let checks = self
                .checks
                .iter()
                .filter(|check| edits <= self.checked && !(shown && covered(check)));
            let index = |line| first.get(&(Some(path.clone()), Some(line))).copied();
            let lines = issue_lines(built.chain(checks), path, &doc.doc, index);
            (!lines.is_empty()).then(|| (path.clone(), lines))
        });
        let build = BuildState {
            compiling: self.compiling,
            auto: self.compiling && self.auto,
            outdated: self.outdated,
            result: self.result.clone(),
            pages: self.made.pages,
            page_limit: self.page_limit(cx),
            lines: lines.collect(),
            issues: listed,
        };
        self.marked = build.lines.keys().cloned().collect();
        cx.publish(SessionSection::Build(build));
    }

    pub fn edited(&mut self, cx: &mut Core, docs: &Docs, path: Option<&str>) {
        self.clock += 1;
        if let Some(path) = path {
            self.edited_at.insert(path.to_owned(), self.clock);
        }
        let outdated = (cx.pdf.built.is_some() || cx.pdf.live.is_some()) && !self.outdated;
        self.outdated |= outdated;
        if outdated || path.is_some_and(|path| self.marked.contains(path)) {
            self.publish(cx, docs);
        }
    }

    pub fn moved(&mut self, from: &str, to: &str) {
        if let Some(edit) = self.edited_at.remove(from) {
            self.edited_at.insert(to.to_owned(), edit);
        }
    }

    /// Starts over from what the build folder holds, as on opening.
    fn forget(&mut self, cx: &mut Core, docs: &Docs) {
        cx.pdf.synctex.forget_built();
        cx.pdf.built = built_pdf(&cx.project);
        (self.outdated, self.result) = (false, None);
        self.read_left(cx);
        self.publish(cx, docs);
        cx.publish(SessionSection::BuildLog(String::new()));
        cx.publish_pdf();
    }

    pub fn main_changed(&mut self, cx: &mut Core, docs: &Docs) {
        self.superseded = true;
        self.forget(cx, docs);
        let building = self.compiling;
        self.stop();
        if cx.auto_compile || building {
            cx.later.push_back(Later::Compile(cx.auto_compile));
        }
    }

    pub fn clean(&mut self, cx: &Core, reply: Pending<()>) {
        self.stop();
        self.cleaners.push(reply);
        if !self.compiling && !self.cleaning {
            self.start_clean(cx);
        }
    }

    fn start_clean(&mut self, cx: &Core) {
        self.cleaning = true;
        let (clean, tx) = (cx.compiler.clean(cx.project.build.clone()), cx.tx.clone());
        tokio::spawn(async move {
            let _ = tx.send(Msg::Cleaned(clean.await));
        });
    }

    pub fn cleaned(
        &mut self,
        cx: &mut Core,
        docs: &Docs,
        result: Result<(), CoreError>,
    ) -> Option<bool> {
        if !std::mem::take(&mut self.cleaning) {
            return None;
        }
        if result.is_ok() {
            self.forget(cx, docs);
        }
        let queued = self.queued.take();
        if let Some(auto) = queued.or((result.is_ok() && cx.auto_compile).then_some(true)) {
            cx.later.push_back(Later::Compile(auto));
        }
        for reply in std::mem::take(&mut self.cleaners) {
            reply.send(result.clone());
        }
        Some(result.is_ok())
    }

    pub fn summary(&self, cx: &Core) -> BuildSummary {
        let last = self.result.as_ref().map(|result| LastBuild {
            ok: result.ok,
            stopped: result.stopped,
            duration_ms: result.duration_ms,
            errors: result.errors.len(),
            warnings: result.warnings.len(),
            bad_boxes: result.bad_boxes.len(),
        });
        BuildSummary {
            compiling: self.compiling,
            outdated: self.outdated,
            last,
            pages: self.made.pages,
            page_limit: self.page_limit(cx),
        }
    }

    /// Whether a check is on a line the build already flagged, where it is left out.
    fn covered(&self) -> impl Fn(&LogItem) -> bool + use<> {
        let built: HashSet<_> = self.built().map(place).collect();
        move |check| built.contains(&place(check))
    }

    /// The last build's errors, warnings and bad boxes, then the checks on lines the build didn't flag, as `publish`
    /// shows them.
    pub fn issues(&self, cx: &Core) -> AgentIssues {
        let covered = self.covered();
        let built = self
            .built()
            .map(|item| issue(item, severity(item), AgentIssueFrom::Build));
        let bad_boxes = (self.bad_boxes().iter())
            .map(|item| issue(item, AgentIssueKind::BadBox, AgentIssueFrom::Build));
        let checks = (self.checks.iter())
            .filter(|check| !covered(check))
            .map(|item| issue(item, severity(item), AgentIssueFrom::Check));
        AgentIssues {
            build: self.summary(cx),
            issues: built.chain(bad_boxes).chain(checks).collect(),
        }
    }

    pub fn checks_done(&mut self, cx: &mut Core, docs: &Docs, checks: Vec<LogItem>, edits: u64) {
        (self.checked, self.checks) = (edits, checks);
        self.publish(cx, docs);
    }

    pub fn stopped(&mut self) {
        for reply in std::mem::take(&mut self.cleaners) {
            reply.send(Err(super::stopped()));
        }
    }
}

pub(super) fn built_pdf(project: &Project) -> Option<String> {
    let pdf = project.built_pdf()?;
    Some(pdf.to_string_lossy().into_owned())
}

impl Actor {
    pub fn compile(&mut self, auto: bool) -> Result<(), CoreError> {
        if auto && self.live.previewing(&self.core) || self.builds.waits(&self.core, auto) {
            return Ok(());
        }
        // What already changed on disk is in this build, and would date it as outdated if it were noted after.
        if self.core.timers.remove(&Timer::Fs).is_some() {
            self.files_changed_on_disk();
        }
        if self.docs.flush_all(&mut self.core, !auto)? {
            self.builds.start(&mut self.core, &self.docs, auto);
        }
        Ok(())
    }

    pub fn build_done(&mut self, result: Result<CompileResult, CoreError>) {
        if !result.as_ref().is_ok_and(|result| result.stopped) {
            self.live.rescan();
        }
        let (queued, built) = self.builds.done(&mut self.core, result);
        if let Some(auto) = queued {
            let _ = self.compile(auto);
        }
        self.builds.announce(&mut self.core, &self.docs, built);
        self.close_when_idle();
    }

    pub fn cleaned(&mut self, result: Result<(), CoreError>) {
        if let Some(ok) = self.builds.cleaned(&mut self.core, &self.docs, result) {
            if ok {
                self.live.restart_soon(&mut self.core);
            }
            self.close_when_idle();
        }
    }
}

pub(super) fn issue_lines<'a>(
    issues: impl IntoIterator<Item = &'a LogItem>,
    path: &str,
    doc: &Document,
    index: impl Fn(u32) -> Option<usize>,
) -> Vec<IssueLine> {
    let mut lines: BTreeMap<u32, Vec<&LogItem>> = BTreeMap::new();
    for item in issues
        .into_iter()
        .filter(|item| item.file.as_deref() == Some(path))
    {
        if let Some(line) = item.line {
            lines.entry(line).or_default().push(item);
        }
    }
    let line = |(line, items): (u32, Vec<&LogItem>)| {
        let (item, others) = (items[0], &items[1..]);
        let command = item.command.as_deref();
        let compact = match command {
            Some(command) => Some(messages::compact_undefined(command)),
            None => (item.fix == Some(Fix::ShellEscape)).then(messages::compact_shell_escape),
        };
        let tokens = command.map_or_else(Vec::new, |command| {
            doc.with(|source| source.command_ranges(line, command))
        });
        IssueLine {
            line,
            error: item.kind == Severity::Error,
            message: item.message.clone(),
            short: item.short.clone(),
            compact,
            tokens,
            others: others.iter().map(|other| other.message.clone()).collect(),
            index: index(line),
        }
    };
    lines.into_iter().map(line).collect()
}

fn place(item: &LogItem) -> (Option<String>, Option<u32>) {
    (item.file.clone(), item.line)
}

fn severity(item: &LogItem) -> AgentIssueKind {
    match item.kind {
        Severity::Error => AgentIssueKind::Error,
        Severity::Warning => AgentIssueKind::Warning,
    }
}

fn issue(item: &LogItem, kind: AgentIssueKind, from: AgentIssueFrom) -> AgentIssue {
    AgentIssue {
        kind,
        from,
        file: item.file.clone(),
        line: item.line,
        message: item.message.text.clone(),
        fix: item.fix.as_ref().map(AgentFix::from),
    }
}
