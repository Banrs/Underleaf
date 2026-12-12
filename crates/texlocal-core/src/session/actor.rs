use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use texlocal_latex::cite::PdfReference;
use texlocal_latex::diff::DiffLine;
use texlocal_latex::logparse::Fix;
use texlocal_latex::lookup;
use texlocal_latex::project::{FileThreads, Indexed};
use texlocal_latex::search::Query;
use texlocal_latex::syntax::SymbolKind;
use texlocal_latex::tidy::{Finding, TidyFix};
use texlocal_latex::wordmatch::{PdfHit, PdfPage};
use tokio::sync::{mpsc, oneshot, watch as signal};
use tokio::time::Instant;

use super::agent::{AgentIssues, FileText, HeadingList, Summary};
use super::agent_edits::{AgentFixed, AgentImported};
use super::bibliography::ImportedReferences;
use super::build::{Builds, Shown, built_pdf};
use super::comments::{Commenting, TodoNotes};
use super::documents::{Docs, Resolution};
use super::edits::{AddedCitation, Fixed, FoundReference, ProjectEdits};
use super::live::Live;
use super::navigate::{BadBoxArea, QuickHelp, QuickOpenItem};
use super::scans::Usages;
use super::state::{Lifecycle, Stopped};
use super::tagging::TaggingFindings;
use super::watch::Tree;
use super::{Compiler, Msg, OnActor, Pending, Preview, Reply, SessionSection, Sessions};
use crate::CoreError;
use crate::changes::ChangesMade;
use crate::convert::ExportedDocument;
use crate::events::{Event, Said, Sent, SessionEvent};
use crate::git::GitState;
use crate::import::{ImportConflict, Imported};
use crate::messages;
use crate::pageimage::{Region, RenderedPage};
use crate::paths::{Project, RelPath};
use crate::projects::{self, Job, Reason, RenameResult, SearchGroup, Snapshot};
use crate::protocol::requests;
use crate::service::{InSession, Service};
use crate::settings::{self, Limits, SettingsPatch, UiPatch, UiState};
use crate::synctex::{ForwardLoc, InverseLoc, PageClick, PageSpan};
use crate::zipchanges::ZipChanges;
use crate::zipexport::ExportedSubmission;

requests! {
    Session(actor: Actor, pending) {
        OpenProject { id: String, auto_compile: bool } -> UiState
            = Err(CoreError::conflict(messages::session_open())),
        CloseProject { discard: Option<bool> } -> bool => actor.close(discard == Some(true), pending),
        SetOptions { auto_compile: bool } -> () = Ok(actor.core.auto_compile = auto_compile),
        Open { path: RelPath } -> Option<String> = actor.open(&path.0),
        Save { reporting: bool } -> bool = actor.docs.save_edits(&mut actor.core, reporting),
        Resolve { path: RelPath, answer: Resolution } -> () = actor.resolve(&path.0, answer),
        Compile {} -> () = actor.compile(false),
        StopCompile {} -> () = Ok(actor.builds.stop()),
        Clean {} -> () => actor.builds.clean(&actor.core, pending),
        Search { query: String, match_case: bool, whole_word: bool } -> Vec<SearchGroup>
            => actor.search(Query::new(&query, match_case, whole_word), pending),
        FindUsages { path: RelPath, offset: u32 } -> Option<Usages> => actor.usages(&path.0, offset, pending),
        LookUp { path: RelPath, offset: u32 } -> Option<QuickHelp> => actor.quick_help(&path.0, offset, pending),
        QuickOpen { query: String } -> Vec<QuickOpenItem> => actor.tree.quick_open(query, pending),
        Replace { query: String, replacement: String, match_case: bool, whole_word: bool } -> ProjectEdits => {
            let replace = actor.replace(Query::new(&query, match_case, whole_word), replacement, false);
            actor.before(Some(Reason::ReplaceAll), replace, pending);
        },
        RenameSymbol { kind: SymbolKind, from: String, to: String } -> ProjectEdits => {
            let rename = actor.rename_symbol(kind, from, to, false);
            actor.before(Some(Reason::Rename), rename, pending);
        },
        ApplyFix { #[schemars(with = "String")] id: Fix } -> Option<Fixed> => actor.fix(id, pending),
        AddCitation { entry: String } -> AddedCitation => actor.add_citation(entry, false, false, pending),
        AddReference { id: String } -> AddedCitation => actor.add_reference(id, false, pending),
        FindReferences { query: String } -> Vec<FoundReference> => actor.find_references(query, false, pending),
        FindInZotero { query: String } -> Vec<FoundReference> => actor.find_references(query, true, pending),
        ReferenceInPdf { path: PathBuf } -> PdfReference => actor.reference_in_pdf(path, pending),
        TidyBibliography {} -> Vec<Finding> => actor.tidy_bibliography(pending),
        ApplyTidyFix { fix: TidyFix } -> ProjectEdits => {
            let fix = actor.tidy_fix(fix, false);
            actor.before(Some(Reason::TidyBibliography), fix, pending);
        },
        ImportReferences { path: PathBuf } -> ImportedReferences => actor.import_references(path, false, pending),
        TaggingReport {} -> TaggingFindings => actor.tagging_report(pending),
        SetTagging { on: bool } -> ProjectEdits => actor.set_tagging(on, false, pending),
        ListVersions {} -> Vec<Snapshot> => actor.history_list(pending),
        SaveVersion { name: String } -> Option<Snapshot> => actor.history_save(name, pending),
        CompareVersion { id: String, path: RelPath } -> Vec<DiffLine> => actor.history_compare(id, path.0, pending),
        RestoreVersion { id: String, paths: Option<Vec<RelPath>> } -> ProjectEdits
            => actor.history_restore(id, paths, false, pending),
        ChangesPdf { from: String, to: PathBuf } -> ChangesMade => actor.changes_pdf(from, to, true, pending),
        GitStatus {} -> GitState => actor.git(|git| async move { git.status().await }, pending),
        GitDiff { path: RelPath, staged: bool } -> Vec<DiffLine>
            => actor.git(move |git| async move { git.diff(&path.0, staged).await }, pending),
        GitStage { paths: Vec<RelPath> } -> GitState
            => actor.git(move |git| async move { git.stage(&paths).await }, pending),
        GitUnstage { paths: Vec<RelPath> } -> GitState
            => actor.git(move |git| async move { git.unstage(&paths).await }, pending),
        GitDiscard { paths: Vec<RelPath> } -> GitState => actor.git_changing(
            Reason::Discard,
            move |git| async move { git.discard(&paths).await },
            pending,
        ),
        GitCommit { message: String } -> String
            => actor.git(move |git| async move { git.commit(&message).await }, pending),
        GitInit {} -> GitState => actor.git(|git| async move { git.init().await }, pending),
        GitPull {} -> GitState => actor.git_changing(Reason::Pull, |git| async move { git.pull().await }, pending),
        GitPush {} -> () => actor.git(|git| async move { git.push().await }, pending),
        GitAbortMerge {} -> GitState
            => actor.git_changing(Reason::AbortMerge, |git| async move { git.abort_merge().await }, pending),
        Rename { from: RelPath, to: String } -> Option<RenameResult> = actor.rename(&from.0, &to),
        CreateEntry { folder: String, name: String, dir: bool } -> String = actor.create_entry(&folder, &name, dir),
        SetSettings { patch: SettingsPatch } -> () = actor.set_settings(&patch, true),
        Trash { path: RelPath } -> Option<PathBuf> = actor.trash(&path.0),
        PutBack { path: RelPath, trashed: PathBuf } -> () = actor.put_back(&path.0, &trashed),
        StartLive {} -> () = Ok(actor.live.start_asked(&mut actor.core, &actor.docs)),
        StopLive {} -> () = Ok(actor.live.stop_asked(&mut actor.core, &actor.docs)),
        LiveView { first: u32, last: u32 } -> () = Ok(actor.live.view(first, last)),
        LiveLog { shown: bool } -> () = Ok(actor.live.show_log(&mut actor.core, &actor.docs, shown)),
        ImportFiles { dir: String, paths: Vec<PathBuf>, conflict: Option<ImportConflict> } -> Imported
            = actor.import(&dir, &paths, conflict),
        ExportZip { dest: PathBuf, for_arxiv: bool } -> () => actor.export(dest, for_arxiv, true, pending),
        ExportDocx { to: PathBuf } -> ExportedDocument => actor.export_docx(to, true, pending),
        ExportSubmission { dest: PathBuf, anonymous: bool } -> ExportedSubmission
            => actor.export_submission(dest, anonymous, true, pending),
        CompareZip { zip: PathBuf } -> ZipChanges => actor.zip_compare(zip, pending),
        ZipDiff { zip: PathBuf, path: RelPath } -> Vec<DiffLine> => actor.zip_diff(zip, path.0, pending),
        AcceptZip { zip: PathBuf, paths: Vec<RelPath>, compared: String } -> ProjectEdits
            => actor.zip_accept(zip, paths, compared, pending),
        SetUiState { patch: UiPatch } -> () = actor.write_ui(patch),
        SynctexForward { file: RelPath, line: u32 } -> ForwardLoc => actor.synctex_forward(file.0, line, pending),
        SynctexInverse { page: f64, x: f64, y: f64, click: Option<PageClick> } -> InverseLoc
            => actor.synctex_inverse(page, x, y, click, pending),
        SynctexMatch { file: RelPath, line: u32, column: usize, pages: Vec<PdfPage> } -> Option<PdfHit>
            => actor.synctex_match(file.0, line, column, pages, pending),
        BadBoxAreas {} -> Vec<BadBoxArea> => actor.bad_box_areas(pending),
        ProjectSummary {} -> Summary = Ok(actor.summary()),
        ReadText { path: RelPath, from: Option<u32>, to: Option<u32> } -> FileText
            => actor.read_text(path.0, from, to, pending),
        Issues {} -> AgentIssues = Ok(actor.builds.issues(&actor.core)),
        BuildAndWait {} -> AgentIssues => actor.build_and_wait(pending),
        LabelIndex { name: Option<String> } -> Vec<Indexed> => actor.tree.indexed(SymbolKind::Label, name, pending),
        CitationIndex { key: Option<String> } -> Vec<Indexed>
            => actor.tree.indexed(SymbolKind::Citation, key, pending),
        Headings {} -> HeadingList => actor.tree.headings(actor.core.limits.words, pending),
        Comments { path: Option<RelPath> } -> Vec<FileThreads> => actor.comments(path, pending),
        CommentAsTodo { path: RelPath, line: u32 } -> TodoNotes => actor.comment_as_todo(path, line, false, pending),
        PageLines { page: u32 } -> Vec<PageSpan> => actor.page_lines(page, pending),
        WriteText { path: RelPath, text: String } -> ProjectEdits
            => actor.change_file(path.0, |_| Ok((crate::lf(text), 0)), pending),
        EditText { path: RelPath, old: String, new: String, all: bool } -> ProjectEdits
            => actor.agent_edit(path, old, new, all, pending),
        AgentRename { kind: SymbolKind, from: String, to: String } -> ProjectEdits
            => {
                let rename = actor.rename_symbol(kind, from, to, true);
                actor.as_agent(rename, pending);
            },
        AgentReplace { query: String, replacement: String, match_case: bool, whole_word: bool } -> ProjectEdits
            => actor.agent_replace(Query::new(&query, match_case, whole_word), replacement, pending),
        AgentRestore { id: String, paths: Option<Vec<RelPath>> } -> ProjectEdits
            => actor.history_restore(id, paths, true, pending),
        AgentAddReference { id: String } -> AddedCitation => actor.add_reference(id, true, pending),
        AgentApplyTidyFix { fix: TidyFix } -> ProjectEdits => {
            let fix = actor.tidy_fix(fix, true);
            actor.as_agent(fix, pending);
        },
        AgentImportReferences { path: PathBuf } -> ImportedReferences
            => actor.import_references(path, true, pending),
        AgentSetTagging { on: bool } -> ProjectEdits => actor.set_tagging(on, true, pending),
        AgentAddComment { path: RelPath, line: u32, text: String, author: String } -> ProjectEdits
            => actor.agent_comment(path, line, Commenting::Add { text, author }, pending),
        AgentReplyComment { path: RelPath, line: u32, text: String, author: String } -> ProjectEdits
            => actor.agent_comment(path, line, Commenting::Reply { text, author }, pending),
        AgentResolveComment { path: RelPath, line: u32 } -> ProjectEdits
            => actor.agent_comment(path, line, Commenting::Resolve, pending),
        AgentCommentAsTodo { path: RelPath, line: u32 } -> TodoNotes
            => actor.comment_as_todo(path, line, true, pending),
        AgentMove { from: RelPath, to: RelPath } -> Option<RenameResult> = actor.agent_move(&from.0, &to.0),
        AgentTrash { path: RelPath } -> Option<PathBuf> = actor.agent_trash(&path.0),
        AgentCreateFolder { path: RelPath } -> String = actor.agent_create_folder(&path.0),
        AgentApplyFix { #[schemars(with = "String")] id: Fix } -> AgentFixed => actor.agent_fix(id, pending),
        AgentImportFiles { folder: String, paths: Vec<PathBuf>, conflict: Option<ImportConflict> } -> AgentImported
            => actor.agent_import(&folder, paths, conflict, pending),
        AgentPutBack { path: RelPath, trashed: PathBuf } -> () = actor.agent_put_back(&path.0, &trashed),
        AgentExportZip { dest: PathBuf, for_arxiv: bool } -> () => actor.agent_export(dest, for_arxiv, pending),
        AgentExportDocx { to: PathBuf } -> ExportedDocument => actor.agent_export_docx(to, pending),
        AgentExportSubmission { dest: PathBuf, anonymous: bool } -> ExportedSubmission
            => actor.agent_export_submission(dest, anonymous, pending),
        AgentChangesPdf { from: String, to: PathBuf } -> ChangesMade => actor.agent_changes_pdf(from, to, pending),
        AgentLookUp { path: RelPath, line: u32, column: u32 } -> Option<QuickHelp>
            => actor.agent_look_up(path.0, line, column, pending),
        PageImage { page: u32, region: Option<Region>, scale: Option<f64> } -> RenderedPage
            => actor.page_image(page, region, scale, pending),
    }
}

impl Session {
    /// Refuses what an agent may not ask for: to open or close a project, to turn shell escape on, by a setting or by
    /// the fix a build offers (`AgentApplyFix` applies the others), to use Git, which it has its own of, to read the
    /// person's Zotero library, or to bring in a zip's changes, which the person chooses file by file.
    pub(super) fn refused_to_agents(&self) -> Option<CoreError> {
        let message = match self {
            Self::OpenProject(_) | Self::CloseProject(_) => messages::not_for_agents(),
            Self::ApplyFix(_) => messages::shell_escape_not_for_agents(),
            Self::SetSettings(SetSettings { patch }) if patch.shell_escape.is_some() => {
                messages::shell_escape_not_for_agents()
            }
            Self::GitStatus(_)
            | Self::GitDiff(_)
            | Self::GitStage(_)
            | Self::GitUnstage(_)
            | Self::GitDiscard(_)
            | Self::GitCommit(_)
            | Self::GitInit(_)
            | Self::GitPull(_)
            | Self::GitPush(_)
            | Self::GitAbortMerge(_) => messages::git_not_for_agents(),
            Self::FindInZotero(_) => messages::zotero_not_for_agents(),
            Self::CompareZip(_) | Self::ZipDiff(_) | Self::AcceptZip(_) => {
                messages::zip_not_for_agents()
            }
            Self::AddReference(AddReference { id })
            | Self::AgentAddReference(AgentAddReference { id })
                if lookup::zotero_key(id).is_some() =>
            {
                messages::zotero_not_for_agents()
            }
            // Only the agent variants enforce the path, overwrite and history rules.
            Self::Resolve(_)
            | Self::Replace(_)
            | Self::RenameSymbol(_)
            | Self::AddCitation(_)
            | Self::AddReference(_)
            | Self::ApplyTidyFix(_)
            | Self::ImportReferences(_)
            | Self::SetTagging(_)
            | Self::CommentAsTodo(_)
            | Self::RestoreVersion(_)
            | Self::Rename(_)
            | Self::CreateEntry(_)
            | Self::Trash(_)
            | Self::PutBack(_)
            | Self::ImportFiles(_)
            | Self::ExportZip(_)
            | Self::ExportDocx(_)
            | Self::ExportSubmission(_)
            | Self::ChangesPdf(_) => messages::invalid_command(),
            _ => return None,
        };
        Some(CoreError::bad_request(message))
    }
}

pub(crate) enum Later {
    Compile(bool),
    Rescan,
    /// The project's limits changed, so what is shown against them is shown again.
    Limits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Timer {
    Autosave,
    Symbols,
    Fs,
    Caret,
    Follow,
    Halting,
    Restart,
    Disk,
    Log,
    Issues,
    Outside,
}

impl Timer {
    fn wait(self) -> Duration {
        Duration::from_millis(match self {
            Self::Autosave => 700,
            Self::Symbols | Self::Caret => 150,
            Self::Fs => 250,
            Self::Follow => 120,
            Self::Halting | Self::Issues => 1000,
            Self::Restart | Self::Disk => 180,
            Self::Log => 200,
            Self::Outside => 3000,
        })
    }
}

enum Stage {
    Open(InSession),
    Closing(InSession, Vec<Pending<bool>>),
    Closed,
}

enum Wake {
    Message(Msg),
    Deadline,
    TexFound,
}

pub(crate) struct Core {
    id: u64,
    pub children: u64,
    pub project: Project,
    pub service: Arc<Service>,
    pub compiler: Arc<dyn Compiler>,
    pub preview: Arc<dyn Preview>,
    events: std::sync::mpsc::Sender<Said>,
    pub tx: mpsc::UnboundedSender<Msg>,
    sent: Sent<SessionSection>,
    pub later: VecDeque<Later>,
    pub timers: BTreeMap<Timer, Instant>,
    pub auto_compile: bool,
    pub pdf: Shown,
    pub history: Arc<std::sync::mpsc::Sender<Job>>,
    pub writes_history: Arc<AtomicBool>,
    // When an agent last changed the project, unless the person saved or the disk changed since.
    pub agent_edited: Option<std::time::Instant>,
    // The limits the project's settings were last shown with.
    pub limits: Limits,
}

impl Core {
    pub fn emit(&self, event: Event) {
        let session = self.id;
        let _ = self
            .events
            .send(Said::Event(SessionEvent { session, event }));
    }

    pub fn publish(&mut self, section: SessionSection) -> bool {
        let Some(said) = self.sent.changed(&section) else {
            return false;
        };
        self.emit(Event::Section(said));
        true
    }

    pub fn after(&mut self, timer: Timer) {
        self.timers.insert(timer, Instant::now() + timer.wait());
    }

    pub fn soon(&mut self, timer: Timer) {
        self.timers
            .entry(timer)
            .or_insert(Instant::now() + timer.wait());
    }
}

pub(crate) struct Actor {
    pub core: Core,
    pub docs: Docs,
    pub builds: Builds,
    tex: signal::Receiver<bool>,
    pub tree: Tree,
    pub live: Live,
    pub snapshots: usize,
    pub queued: VecDeque<OnActor>,
    stage: Stage,
}

impl Actor {
    pub fn new(
        sessions: &Sessions,
        id: u64,
        opening: OpenProject,
        docs: Docs,
        tx: mpsc::UnboundedSender<Msg>,
    ) -> Result<(Self, UiState), CoreError> {
        let OpenProject {
            id: project_id,
            auto_compile,
        } = opening;
        let (project, in_session) = sessions.service.in_session(&project_id)?;
        let nodes = projects::file_tree(&project)?;
        let tree = Tree::new(&project, &nodes, sessions.watch.then(|| tx.clone()));
        let pdf = Shown {
            built: built_pdf(&project),
            ..Shown::default()
        };
        let ui = settings::read_ui(&project.ui);
        let mut timers = BTreeMap::from([(Timer::Symbols, Instant::now())]);
        if ui.live_preview && sessions.preview.available(&sessions.service.tool_paths().1) {
            timers.insert(Timer::Restart, Instant::now());
        }
        let mut later = VecDeque::new();
        if auto_compile && pdf.built.is_none() {
            later.push_back(Later::Compile(true));
        }
        let history = sessions.service.history(&project);
        let limits = settings::read_settings(&project.settings).limits();
        let core = Core {
            id,
            children: sessions.service.processes.owner(),
            project,
            service: Arc::clone(&sessions.service),
            compiler: Arc::clone(&sessions.compiler),
            preview: Arc::clone(&sessions.preview),
            events: sessions.hub.queue.clone(),
            tx,
            sent: Sent::default(),
            later,
            timers,
            auto_compile,
            pdf,
            history,
            writes_history: Arc::new(AtomicBool::new(true)),
            agent_edited: None,
            limits,
        };
        let mut builds = Builds::default();
        builds.read_left(&core);
        let mut actor = Self {
            core,
            docs,
            builds,
            tex: sessions.service.tex_found.subscribe(),
            tree,
            live: Live::default(),
            snapshots: 0,
            queued: VecDeque::new(),
            stage: Stage::Open(in_session),
        };
        actor.reopen(ui.file.clone());
        actor.publish_all(nodes);
        actor.core.opened_history();
        Ok((actor, ui))
    }

    pub async fn run(
        mut self,
        mut rx: mpsc::UnboundedReceiver<Msg>,
        mut runtime_gone: oneshot::Receiver<()>,
    ) {
        let mut woken = None;
        loop {
            let step = catch_unwind(AssertUnwindSafe(|| {
                match woken.take() {
                    Some(Wake::Message(message)) => self.handle(message),
                    Some(Wake::Deadline) => self.fire(),
                    Some(Wake::TexFound) => self.tex_changed(),
                    None => {}
                }
                self.run_later();
                self.answer_build_waiters();
                self.close_hidden();
            }));
            if step.is_err() {
                return self.stopped(&mut rx);
            }
            if matches!(self.stage, Stage::Closed) {
                return;
            }
            let deadline = self.core.timers.values().min().copied();
            let sleep = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now));
            let waiting_for_tex = self.builds.waiting_for_tex;
            woken = tokio::select! {
                biased;
                _ = &mut runtime_gone => return,
                message = rx.recv() => match message {
                    Some(message) => Some(Wake::Message(message)),
                    None => return,
                },
                () = sleep, if deadline.is_some() => Some(Wake::Deadline),
                Ok(()) = self.tex.changed(), if waiting_for_tex => Some(Wake::TexFound),
            };
        }
    }

    fn tex_changed(&mut self) {
        if *self.tex.borrow_and_update() {
            self.builds.tex_found(&mut self.core);
        }
    }

    fn stopped(&mut self, rx: &mut mpsc::UnboundedReceiver<Msg>) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _ = self.docs.flush_all(&mut self.core, false);
            self.builds.stop();
            self.live.stop(&mut self.core, &self.docs);
        }));
        self.core.stop_history(false);
        let stopped = Stopped {
            unsaved: self.docs.dirty_paths(),
        };
        self.docs.stopped(&mut self.core);
        self.core
            .publish(SessionSection::Lifecycle(Lifecycle::Stopped(stopped)));
        for close in self.end() {
            close.send(Err(super::stopped()));
        }
        rx.close();
        while let Ok(message) = rx.try_recv() {
            match message {
                Msg::Command(_, reply) => reply.send(Err(super::stopped())),
                Msg::Snapshotted(finish) => finish(self),
                _ => {}
            }
        }
        while let Some(queued) = self.queued.pop_front() {
            queued(self);
        }
        self.builds.stopped();
    }

    fn handle(&mut self, message: Msg) {
        if let Stage::Closing(_, closes) = &mut self.stage {
            return match message {
                Msg::Command(Session::CloseProject(_), reply) => closes.push(Pending::new(reply)),
                Msg::Command(_, reply) => reply.send(Err(super::gone())),
                Msg::BuildDone(result) => self.build_done(result),
                Msg::Cleaned(result) => self.cleaned(result),
                Msg::Snapshotted(finish) => {
                    finish(self);
                    self.close_when_idle();
                }
                _ => {}
            };
        }
        let (cx, docs) = (&mut self.core, &self.docs);
        match message {
            Msg::Edited { doc, version, edit } => self.edited(doc, version, &edit),
            Msg::Selected { doc, caret } => {
                if let Some(path) = docs.path_of(doc) {
                    self.docs.caret = Some((path.clone(), caret));
                    self.live.caret(cx, path, caret);
                }
            }
            Msg::Command(command, reply) => command.run(self, reply),
            Msg::BuildDone(result) => self.build_done(result),
            Msg::Cleaned(result) => self.cleaned(result),
            Msg::Symbols { seq, edits, result } => {
                if let Some((checks, outline, threads)) = self.tree.scanned(seq, result) {
                    self.builds.checks_done(cx, docs, checks, edits);
                    let outline = outline.against(cx.limits.words);
                    cx.publish(SessionSection::Outline(Some(outline)));
                    cx.publish(SessionSection::Comments(threads));
                }
            }
            Msg::Live(generation, event) => self.live.event(cx, docs, generation, event),
            Msg::Snapshotted(finish) => finish(self),
            Msg::Fs(changes) => self.tree.changed(cx, changes),
        }
    }

    fn fire(&mut self) {
        let now = Instant::now();
        while let Some((&timer, _)) = self.core.timers.iter().find(|(_, at)| **at <= now) {
            self.core.timers.remove(&timer);
            let (cx, docs) = (&mut self.core, &self.docs);
            match timer {
                Timer::Autosave => self.docs.autosave(cx),
                Timer::Symbols => self.tree.scan(cx, docs, self.builds.clock),
                Timer::Fs => self.files_changed_on_disk(),
                Timer::Caret => self.live.caret_settled(),
                Timer::Follow => self.live.follow(cx, docs),
                Timer::Halting => self.live.halted(cx, docs, true),
                Timer::Restart => self.live.start(cx, docs),
                Timer::Disk => self.live.refresh_disk(cx, docs),
                Timer::Log => self.live.publish_log(cx),
                Timer::Issues => self.live.issues_settled(cx, docs, &self.tree),
                Timer::Outside => cx.outside_settled(),
            }
        }
    }

    fn run_later(&mut self) {
        while let Some(next) = self.core.later.pop_front() {
            if !matches!(self.stage, Stage::Open(_)) {
                self.core.later.clear();
                return;
            }
            match next {
                Later::Compile(auto) => {
                    let _ = self.compile(auto);
                }
                Later::Rescan => self.live.rescan(),
                Later::Limits => {
                    self.builds.publish(&mut self.core, &self.docs);
                    self.core.soon(Timer::Symbols);
                }
            }
        }
    }

    /// Saves first; discarding, it saves what it can and closes anyway.
    fn close(&mut self, discard: bool, reply: Pending<bool>) {
        match self.docs.flush_all(&mut self.core, !discard) {
            Ok(true) => {}
            _ if discard => {}
            flushed => return reply.send(flushed),
        }
        let Stage::Open(held) = std::mem::replace(&mut self.stage, Stage::Closed) else {
            unreachable!("a closing session queues its closes")
        };
        self.stage = Stage::Closing(held, vec![reply]);
        self.core
            .publish(SessionSection::Lifecycle(Lifecycle::Closing));
        self.builds.stop();
        self.live.stop(&mut self.core, &self.docs);
        self.docs.clear();
        self.core.timers.clear();
        self.close_when_idle();
    }

    pub fn closing(&self) -> bool {
        matches!(self.stage, Stage::Closing(..))
    }

    pub fn close_when_idle(&mut self) {
        if self.builds.busy() || self.snapshots > 0 || !matches!(self.stage, Stage::Closing(..)) {
            return;
        }
        self.core.stop_history(true);
        let closes = self.end();
        self.core
            .publish(SessionSection::Lifecycle(Lifecycle::Closed));
        self.core.service.relist();
        for close in closes {
            close.send(Ok(true));
        }
    }

    fn end(&mut self) -> Vec<Pending<bool>> {
        self.core.service.processes.end(self.core.children);
        match std::mem::replace(&mut self.stage, Stage::Closed) {
            Stage::Closing(held, closes) => {
                drop(held);
                closes
            }
            _ => Vec::new(),
        }
    }
}
