//! Git, as the system's `git` runs it.
//!
//! Every run goes through `Git::run`. It asks no one anything, runs in the C locale without the environment's `GIT_`
//! variables, and names the repository and its work tree. A project folder can come from someone else with its `.git`,
//! whose config and hooks can name programs for git to run, so every run turns off hooks and the file system monitor,
//! allows only https, ssh and local transports, and a repository whose own config names a program in a setting that
//! can't be turned off for good (a filter, merge or diff driver, a credential helper, a signing program, an ssh
//! command) is refused, naming the setting. So is one whose own config says which transports git may use, or sets a
//! proxy or how a server's certificate is checked: a run can't set those back without setting the person's own aside.
//! The person's own config and the system's are theirs, and used as they are.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Serialize;
use texlocal_latex::diff::DiffLine;

use crate::atomic::temp_builder;
use crate::error::CoreError;
use crate::packages::said;
use crate::paths::{Project, RelPath, relative, sanitize_name};
use crate::process::{self, MAX_OUTPUT, Processes, Ran};
use crate::projects::{self, ProjectInfo};
use crate::service::Service;
use crate::settings::write_settings;
use crate::{BUILD_DIR, LITTER, SETTINGS_FILE, import, lossy_string, messages, sys, tex};

const LOCAL: Duration = Duration::from_secs(60);
const NETWORK: Duration = Duration::from_secs(300);

/// Given to every run: no hooks, no file system monitor, nothing done in a submodule, whose own config nothing here
/// has read, no guessed identity, and only these transports.
const SAFE: [&str; 10] = [
    "core.fsmonitor=false",
    "core.hooksPath=/dev/null",
    "submodule.recurse=false",
    "push.recurseSubmodules=no",
    "user.useConfigOnly=true",
    "credential.interactive=false",
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.ssh.allow=always",
    "protocol.file.allow=always",
];

/// What receives a push to a folder on this computer: git runs it without the settings given to the push, on a
/// repository whose own config nothing here has read. It runs no hook, writes no file of a branch checked out there,
/// which could run a filter, and leaves the housekeeping, which can name a program too.
const RECEIVE_HERE: &str = "git -c core.hooksPath=/dev/null -c core.alternateRefsCommand=true \
    -c receive.denyCurrentBranch=refuse -c receive.autogc=false receive-pack";

/// What git said when it wanted a sign-in it didn't have.
const SIGN_IN: [&str; 6] = [
    "terminal prompts disabled",
    "Authentication failed",
    "could not read Username",
    "could not read Password",
    "Permission denied (publickey",
    "returned error: 403",
];

#[derive(Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GitState {
    pub repository: bool,
    // The repository's folder when it holds the project's folder rather than being it; only the project's files
    // are listed.
    pub inside: Option<String>,
    // None while no branch is checked out.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub merging: bool,
    // The URL of the upstream's remote, else of the only remote, without any credentials in it.
    pub remote: Option<String>,
    pub files: Vec<GitFile>,
}

#[derive(Serialize, JsonSchema)]
pub struct GitFile {
    pub path: String,
    // The path it was renamed from.
    pub from: Option<String>,
    pub staged: Option<GitChange>,
    pub unstaged: Option<GitChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GitChange {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl GitState {
    fn conflicted(&self) -> bool {
        (self.files.iter()).any(|file| file.unstaged == Some(GitChange::Conflicted))
    }

    /// The paths chosen that changed, a renamed file's with the one it was renamed from.
    fn changed(&self, chosen: &[RelPath]) -> BTreeSet<&str> {
        let chosen: BTreeSet<_> = chosen.iter().map(|path| path.0.as_str()).collect();
        let files = self.files.iter();
        let files = files.filter(|file| chosen.contains(file.path.as_str()));
        let both = files.flat_map(|file| {
            let renamed = file.staged == Some(GitChange::Renamed);
            [Some(&file.path), file.from.as_ref().filter(|_| renamed)]
        });
        both.flatten().map(String::as_str).collect()
    }
}

#[derive(Clone)]
pub(crate) struct Git {
    processes: Arc<Processes>,
    owner: Option<u64>,
    program: PathBuf,
    path_env: String,
    global: Option<PathBuf>,
    root: PathBuf,
    // The project's build folder, when it is in the project.
    build: Option<String>,
    // An index for git to read and write in place of the repository's own.
    index: Option<PathBuf>,
}

impl Git {
    pub fn new(
        service: &Service,
        owner: Option<u64>,
        project: &Project,
    ) -> Result<Self, CoreError> {
        let build = relative(&project.root, &project.build);
        Self::at(service, owner, &project.root, build)
    }

    fn at(
        service: &Service,
        owner: Option<u64>,
        root: &Path,
        build: Option<String>,
    ) -> Result<Self, CoreError> {
        let path_env = service.tool_paths().0;
        let dirs = std::env::split_paths(&path_env).filter(|dir| dir.is_absolute());
        let program = dirs
            .filter_map(|dir| tex::executable(&dir, "git"))
            .find(|git| sys::git_runs(git))
            .ok_or_else(|| CoreError::unavailable(messages::no_git()))?;
        Ok(Self {
            processes: Arc::clone(&service.processes),
            owner,
            program,
            path_env,
            global: service.git_config(),
            root: root.to_owned(),
            build,
            index: None,
        })
    }

    /// Runs git in the project's folder, on the repository whose `.git` is in `top` when given.
    async fn run(
        &self,
        top: Option<&Path>,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        timeout: Duration,
    ) -> Result<Ran, CoreError> {
        let mut command = process::tool(&self.program, &self.path_env);
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(key);
            }
        }
        // An empty GIT_ASKPASS also keeps a config's core.askPass from asking.
        command
            .env_remove("SSH_ASKPASS")
            .env("LC_ALL", "C")
            // Even after "--", Git interprets names such as "*.tex" as pathspecs by default.
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GIT_EDITOR", "true");
        if let Some(global) = &self.global {
            command
                .env("GIT_CONFIG_GLOBAL", global)
                .env("GIT_CONFIG_NOSYSTEM", "1");
        }
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        if let Some(top) = top {
            // Named, so that a config's core.worktree can't move the work tree.
            command.arg("--git-dir").arg(top.join(".git"));
            command.arg("--work-tree").arg(top);
        }
        for setting in SAFE {
            command.args(["-c", setting]);
        }
        command.current_dir(&self.root).args(args);
        let ran = process::run_apart(&self.processes, self.owner, command, Some(timeout)).await?;
        if ran.timed_out {
            return Err(CoreError::unavailable(messages::git_timed_out()));
        }
        Ok(ran)
    }

    /// What git printed when run on the repository in `top`, or why it failed.
    async fn local(
        &self,
        top: &Path,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> Result<String, CoreError> {
        printed(self.run(Some(top), args, LOCAL).await?)
    }

    /// The folder holding the repository's `.git`: the project's own, else the nearest folder above it with one.
    fn top(&self) -> Option<PathBuf> {
        let mut dirs = self.root.ancestors();
        let top = dirs.find(|dir| fs::symlink_metadata(dir.join(".git")).is_ok());
        top.map(Path::to_owned)
    }

    /// The repository's folder and its config, refusing a config that names a program for git to run.
    async fn repository(&self) -> Result<(PathBuf, Config), CoreError> {
        let top = (self.top()).ok_or_else(|| CoreError::not_found(messages::no_repository()))?;
        let listed = self
            .local(&top, "config --list --show-scope -z".split(' '))
            .await?;
        // Every setting must be checked before we use the repository.
        if listed.len() as u64 >= MAX_OUTPUT {
            return Err(CoreError::bad_request(messages::too_large("Git config")));
        }
        Ok((top, Config::read(&listed)?))
    }

    pub async fn status(&self) -> Result<GitState, CoreError> {
        match self.top() {
            Some(_) => Ok(self.opened().await?.2),
            None => Ok(GitState::default()),
        }
    }

    /// The repository, as `repository` gives it, and its state.
    async fn opened(&self) -> Result<(PathBuf, Config, GitState), CoreError> {
        let (top, config) = self.repository().await?;
        let state = self.state(&top, &config).await?;
        Ok((top, config, state))
    }

    async fn state(&self, top: &Path, config: &Config) -> Result<GitState, CoreError> {
        let paths = "rev-parse --git-path info/exclude --git-path MERGE_HEAD".split(' ');
        let paths = self.local(top, paths).await?;
        let mut paths = paths.lines().map(|path| self.root.join(path));
        let prefix = self.prefix(top);
        if let Some(exclude) = paths.next().filter(|path| !path.is_symlink()) {
            // A repository that can't be written to still has a status, with TeXLocal's own files in it.
            let _ = self.exclude(&exclude, &prefix);
        }
        let status =
            "status --porcelain=v2 -z --branch --untracked-files=all --ignore-submodules=all -- .";
        let status = status.split(' ');
        let status = self.local(top, status).await?;
        let mut state = parse(&status, &prefix);
        state.repository = true;
        state.inside = (!prefix.is_empty()).then(|| top.to_string_lossy().into_owned());
        state.merging = paths.next().is_some_and(|head| head.is_file());
        let remote = config.remote(state.branch.as_deref());
        let url = remote.and_then(|remote| config.get(&format!("remote.{remote}.url")));
        state.remote = url.map(without_credentials);
        Ok(state)
    }

    /// The project's folder as the repository names it, with the `/` after it: empty when it is the repository's own.
    fn prefix(&self, top: &Path) -> String {
        match relative(top, &self.root).unwrap_or_default().as_str() {
            "" => String::new(),
            inside => format!("{inside}/"),
        }
    }

    /// Keeps TeXLocal's own files out of the repository through its `info/exclude`, which is none of the project's
    /// files: the settings, the build folder, and what begins with `.texlocal-` (the history, files being written).
    fn exclude(&self, file: &Path, prefix: &str) -> Result<(), CoreError> {
        let prefix = literal(prefix);
        let mut private = vec![format!("/{prefix}{SETTINGS_FILE}"), format!("{LITTER}*")];
        let build = self
            .build
            .iter()
            .map(|build| format!("/{prefix}{}/", literal(build)));
        private.extend(build);
        let kept = match fs::read(file) {
            Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
            read => read?,
        };
        let kept = String::from_utf8_lossy(&kept);
        private.retain(|line| !kept.lines().any(|kept| kept == line));
        if private.is_empty() {
            return Ok(());
        }
        let after = if kept.is_empty() || kept.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        fs::create_dir_all(file.parent().unwrap_or(&self.root))?;
        let mut file = OpenOptions::new().create(true).append(true).open(file)?;
        Ok(writeln!(file, "{after}{}", private.join("\n"))?)
    }

    /// The lines that changed in a file: from the last commit to the index when `staged`, else from the index to
    /// the file.
    pub async fn diff(&self, path: &str, staged: bool) -> Result<Vec<DiffLine>, CoreError> {
        let (top, _) = self.repository().await?;
        let index = match self.blob(&top, &format!(":./{path}")).await? {
            // In a conflict the index has each side's: the second is this branch's.
            None => self.blob(&top, &format!(":2:./{path}")).await?,
            index => index,
        };
        let (old, new) = match staged {
            true => (self.blob(&top, &format!("HEAD:./{path}")).await?, index),
            false => (index, projects::read_for_diff(&self.root.join(path))?),
        };
        projects::diff(path, old.unwrap_or_default(), new.unwrap_or_default())
    }

    /// A file as the index or a commit has it, if it has the file.
    async fn blob(&self, top: &Path, name: &str) -> Result<Option<Vec<u8>>, CoreError> {
        let ran = self.run(Some(top), ["cat-file", "blob", name], LOCAL);
        let ran = ran.await?;
        Ok((ran.code == 0).then_some(ran.out))
    }

    pub async fn stage(&self, paths: &[RelPath]) -> Result<GitState, CoreError> {
        let (top, config, state) = self.opened().await?;
        // Git refuses to add a file whose deletion is staged already.
        let settled = state.files.iter().filter(|file| file.unstaged.is_none());
        let settled: BTreeSet<_> = settled.map(|file| file.path.as_str()).collect();
        let paths = paths.iter().map(|path| path.0.as_str());
        let paths: Vec<_> = paths.filter(|path| !settled.contains(path)).collect();
        if !paths.is_empty() {
            self.local(&top, ["add", "--"].into_iter().chain(paths))
                .await?;
        }
        self.state(&top, &config).await
    }

    pub async fn unstage(&self, paths: &[RelPath]) -> Result<GitState, CoreError> {
        let (top, config, state) = self.opened().await?;
        let paths = state.changed(paths);
        // 'reset --' without paths unstages the entire repository.
        if !paths.is_empty() {
            let reset = ["reset", "--quiet", "--"].into_iter();
            self.local(&top, reset.chain(paths)).await?;
        }
        self.state(&top, &config).await
    }

    /// Puts the files back as the last commit has them, staged and not; a file it hasn't goes to the Trash.
    pub async fn discard(&self, paths: &[RelPath]) -> Result<GitState, CoreError> {
        let (top, config, state) = self.opened().await?;
        let changed = state.changed(paths);
        if changed.is_empty() {
            return Ok(state);
        }
        let listed = "ls-tree -r -z --name-only HEAD --".split(' ');
        let listed = listed.chain(changed.iter().copied());
        let listed = self.run(Some(&top), listed, LOCAL).await?;
        // Before the first commit there is nothing to go back to.
        let listed = match String::from_utf8_lossy(&listed.err) {
            err if err.contains("Not a valid object name HEAD") => String::new(),
            _ => printed(listed)?,
        };
        let listed: BTreeSet<_> = listed.split('\0').collect();
        let (committed, new): (Vec<_>, Vec<_>) =
            changed.into_iter().partition(|path| listed.contains(path));
        if !committed.is_empty() {
            let restore = "restore --source=HEAD --staged --worktree --".split(' ');
            self.local(&top, restore.chain(committed)).await?;
        }
        if !new.is_empty() {
            let forget = "rm --cached --force --quiet --ignore-unmatch --".split(' ');
            self.local(&top, forget.chain(new.iter().copied())).await?;
            for path in new {
                let abs = self.root.join(path);
                if !fs::symlink_metadata(&abs).is_err_and(|err| err.kind() == ErrorKind::NotFound) {
                    sys::trash(&abs)?;
                }
            }
        }
        self.state(&top, &config).await
    }

    /// Commits what is staged, or concludes a merge, answering with the commit's short id. In a larger repository
    /// the commit takes what is staged under the project's folder, and what is staged elsewhere stays staged; a merge
    /// is the whole repository's to conclude.
    pub async fn commit(&self, message: &str) -> Result<String, CoreError> {
        let message = message.trim();
        if message.is_empty() {
            return Err(CoreError::bad_request(messages::commit_needs_message()));
        }
        let (top, _, state) = self.opened().await?;
        if state.conflicted() {
            return Err(CoreError::conflict(messages::conflicts_left()));
        }
        if !state.merging && state.files.iter().all(|file| file.staged.is_none()) {
            return Err(CoreError::bad_request(messages::nothing_staged()));
        }
        // Other files can be staged between checking the index and making the commit.
        if !state.merging && top != self.root {
            self.commit_folder(&top, message).await?;
        } else {
            let commit = ["commit", "--quiet", "--no-verify", "--message", message];
            self.local(&top, commit).await?;
        }
        let id = self.local(&top, ["rev-parse", "--short", "HEAD"]).await?;
        Ok(id.trim().to_owned())
    }

    /// Commits the project's folder as the index has it over the last commit, whose other files the new commit keeps
    /// as they were. Its tree is put together in an index of its own, so the repository's index keeps what it holds
    /// and what is staged elsewhere stays staged. `git commit` takes the whole index, or with paths what the files
    /// hold rather than what is staged.
    async fn commit_folder(&self, top: &Path, message: &str) -> Result<(), CoreError> {
        let git_dir = self.local(top, ["rev-parse", "--git-dir"]).await?;
        let scratch = temp_builder().tempdir_in(self.root.join(git_dir.trim_end()))?;
        let index = Some(scratch.path().join("index"));
        let apart = Self {
            index,
            ..self.clone()
        };
        let head = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
        let head = self.run(Some(top), head, LOCAL).await?;
        let head = (head.code == 0).then(|| lossy_string(head.out).trim().to_owned());
        let last = head.as_deref().unwrap_or("--empty");
        apart.local(top, ["read-tree", last]).await?;
        let staged = self.local(top, ["write-tree"]).await?;
        // Replace just this folder, including deletions, in the scratch index.
        let restore = ["restore", "--staged", "--source", staged.trim(), "--", "."];
        apart.local(top, restore).await?;
        let tree = apart.local(top, ["write-tree"]).await?;
        let mut commit = vec!["commit-tree", "-m", message];
        commit.extend(head.iter().flat_map(|head| ["-p", head.as_str()]));
        // `commit-tree` signs only when told to, where `commit` goes by the person's setting.
        let signs = "config --bool --default false --get commit.gpgsign".split(' ');
        if self.local(top, signs).await?.trim() == "true" {
            commit.push("-S");
        }
        commit.push(tree.trim());
        let commit = self.local(top, commit).await?;
        let subject = message.lines().next().unwrap_or_default();
        let log = match &head {
            Some(_) => format!("commit: {subject}"),
            None => format!("commit (initial): {subject}"),
        };
        // Refused if the branch moved meanwhile: its last commit is named, or that there was none.
        let was = head.as_deref().unwrap_or_default();
        let moved = ["update-ref", "-m", &log, "HEAD", commit.trim(), was];
        self.local(top, moved).await?;
        Ok(())
    }

    /// Makes the project's folder a repository, with no commit.
    pub async fn init(&self) -> Result<GitState, CoreError> {
        self.local(&self.root, ["init", "--quiet"]).await?;
        self.status().await
    }

    /// Merges the upstream's new commits. Stopped by conflicts, the merge is left for the person to resolve. Refused
    /// while conflicts are left from before: Git merges nothing then, and conflicts after it wouldn't be this pull's.
    pub async fn pull(&self) -> Result<GitState, CoreError> {
        let (top, config, state) = self.opened().await?;
        if state.conflicted() {
            return Err(CoreError::conflict(messages::conflicts_left()));
        }
        let pull = "pull --no-rebase --no-edit --no-stat --no-recurse-submodules --upload-pack=git-upload-pack";
        let ran = self.run(Some(&top), pull.split(' '), NETWORK).await?;
        let state = self.state(&top, &config).await?;
        if ran.code != 0 && !state.conflicted() {
            // Git names the files in conflict, here outside the project, in its output.
            return Err(failed(&lossy_string([ran.err, ran.out].concat())));
        }
        Ok(state)
    }

    /// Pushes the branch to its upstream, setting it on the first push to the only remote. Never forced.
    pub async fn push(&self) -> Result<(), CoreError> {
        let (top, config, state) = self.opened().await?;
        let no_upstream = || CoreError::bad_request(messages::no_upstream());
        let branch = state.branch.ok_or_else(no_upstream)?;
        let remote = config.remote(Some(&branch)).ok_or_else(no_upstream)?;
        let upstream = config.get(&format!("branch.{branch}.merge"));
        let upstream = upstream.map(|merge| format!("HEAD:{merge}"));
        let urls = ["remote", "get-url", "--push", "--all", "--", remote];
        let urls = self.local(&top, urls).await?;
        let receive = match urls.lines().any(is_here) {
            true => RECEIVE_HERE,
            false => "git-receive-pack",
        };
        let mut push = vec!["push", "--receive-pack", receive];
        match &upstream {
            Some(upstream) => push.extend(["--", remote, upstream]),
            None => push.extend(["--set-upstream", "--", remote, &branch]),
        }
        let ran = self.run(Some(&top), push, NETWORK).await?;
        let said = lossy_string(ran.err);
        match ran.code {
            0 => Ok(()),
            _ if said.contains("[rejected]") => Err(CoreError::conflict(messages::push_rejected())),
            _ => Err(failed(&said)),
        }
    }

    /// Puts the files back as they were before the merge began.
    pub async fn abort_merge(&self) -> Result<GitState, CoreError> {
        let (top, config) = self.repository().await?;
        self.local(&top, ["merge", "--abort"]).await?;
        self.state(&top, &config).await
    }
}

/// Clones `url` into a new project of the library, named `name` or as the URL suggests, its main file found as a
/// zip's is. A failed clone leaves nothing behind.
pub(crate) async fn clone(
    service: &Service,
    url: &str,
    name: Option<String>,
) -> Result<ProjectInfo, CoreError> {
    let url = url.trim();
    if url.is_empty() || url.starts_with('-') {
        return Err(CoreError::bad_request(messages::not_a_git_url(url)));
    }
    let name = sanitize_name(&name.unwrap_or_else(|| named(url)))?;
    let folder = projects::project_folder(service)?;
    let root = folder.path();
    let git = Git::at(service, None, root, Some(BUILD_DIR.to_owned()))?;
    let clone = "clone --quiet --no-recurse-submodules --upload-pack=git-upload-pack --".split(' ');
    printed(git.run(None, clone.chain([url, "."]), NETWORK).await?)?;
    let settings = root.join(SETTINGS_FILE);
    if !settings.exists() {
        let guessed = import::guessed_settings(root, None)?;
        if guessed.main_file.is_none() {
            return Err(CoreError::bad_request(messages::no_tex(&name)));
        }
        write_settings(&settings, &guessed)?;
    }
    git.status().await?;
    projects::name_project(service, &name, folder)
}

/// Whether git takes a URL for a path on this computer, as it does one without a host before its first slash.
fn is_here(url: &str) -> bool {
    url.starts_with("file://") || !url.split('/').next().is_some_and(|host| host.contains(':'))
}

/// The name a URL suggests: its last part, without `.git`.
fn named(url: &str) -> String {
    let last = url.trim_end_matches('/').rsplit(['/', ':']).next();
    let last = last.unwrap_or(url);
    last.strip_suffix(".git").unwrap_or(last).to_owned()
}

/// What git printed, or why it failed.
fn printed(ran: Ran) -> Result<String, CoreError> {
    match ran.code {
        0 => Ok(lossy_string(ran.out)),
        _ => Err(failed(&lossy_string(ran.err))),
    }
}

fn failed(said_by_git: &str) -> CoreError {
    if SIGN_IN.iter().any(|sign_in| said_by_git.contains(sign_in)) {
        return CoreError::denied(messages::git_sign_in());
    }
    if said_by_git.contains("Please tell me who you are") {
        return CoreError::bad_request(messages::git_no_identity());
    }
    CoreError::internal(messages::git_failed(said(said_by_git)))
}

/// The config as git lists it, every scope's.
struct Config(Vec<(String, String)>);

impl Config {
    fn read(listed: &str) -> Result<Self, CoreError> {
        let mut fields = listed.split('\0');
        let mut entries = Vec::new();
        while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
            let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
            let own = matches!(scope, "local" | "worktree");
            if own && runs_a_program(key) {
                return Err(CoreError::denied(messages::git_runs_a_program(key)));
            }
            if own && changes_the_connection(key) {
                return Err(CoreError::denied(messages::git_changes_connection(key)));
            }
            entries.push((key.to_owned(), value.to_owned()));
        }
        Ok(Self(entries))
    }

    fn get(&self, key: &str) -> Option<&str> {
        let mut entries = self.0.iter().rev();
        entries
            .find(|(k, _)| k == key)
            .map(|(_, value)| value.as_str())
    }

    /// The remote of `branch`'s upstream, else the only remote.
    fn remote(&self, branch: Option<&str>) -> Option<&str> {
        let upstream = branch.and_then(|branch| self.get(&format!("branch.{branch}.remote")));
        let remotes: BTreeSet<&str> = (self.0.iter())
            .filter_map(|(key, _)| key.strip_prefix("remote.")?.strip_suffix(".url"))
            .collect();
        upstream.or_else(|| match remotes.len() {
            1 => remotes.first().copied(),
            _ => None,
        })
    }
}

/// Whether a setting, as git lists it, names a program for git to run that no setting given to a run turns off.
fn runs_a_program(key: &str) -> bool {
    let section = key.split('.').next().unwrap_or_default();
    let name = key.rsplit('.').next().unwrap_or_default();
    matches!(
        (section, name),
        ("filter", "clean" | "smudge" | "process")
            | ("merge", "driver")
            | ("diff", "command" | "textconv" | "external")
            | ("credential", "helper")
            | ("gpg", "program" | "defaultkeycommand")
            | ("core", "sshcommand" | "alternaterefscommand")
            | ("gc", "recentobjectshook")
            | ("hook", "command")
    )
}

/// Whether a setting, as git lists it, says which transports git may use, which machine it connects through, how it
/// checks the server that answers, or that it writes a file of cookies.
fn changes_the_connection(key: &str) -> bool {
    let section = key.split('.').next().unwrap_or_default();
    let name = key.rsplit('.').next().unwrap_or_default();
    let checks = [
        "sslverify",
        "sslcainfo",
        "sslcapath",
        "sslversion",
        "sslcipherlist",
        "sslbackend",
        "ssltry",
        "schannelcheckrevoke",
        "schannelusesslcainfo",
        "curloptresolve",
        "followredirects",
        "savecookies",
    ];
    match section {
        "protocol" => true,
        "http" => name.starts_with("proxy") || checks.contains(&name),
        "remote" => name.starts_with("proxy"),
        _ => false,
    }
}

/// The state `git status --porcelain=v2 -z --branch` gives, with the paths made relative to the project, whose
/// path in the repository is `prefix`.
fn parse(status: &str, prefix: &str) -> GitState {
    let mut state = GitState::default();
    let own = |path: &str| path.strip_prefix(prefix).unwrap_or(path).to_owned();
    // The output cap can fall in the middle of a path, including the source of a rename.
    let mut entries = status
        .split_inclusive('\0')
        .map_while(|s| s.strip_suffix('\0'));
    while let Some(entry) = entries.next() {
        let Some((kind, rest)) = entry.split_once(' ') else {
            continue;
        };
        let (path, from, staged, unstaged) = match kind {
            "#" => {
                header(&mut state, rest);
                continue;
            }
            "1" | "2" => {
                let Some((xy, path)) = fields(rest, if kind == "1" { 8 } else { 9 }) else {
                    continue;
                };
                let from = if kind == "2" {
                    let Some(from) = entries.next() else { break };
                    Some(own(from))
                } else {
                    None
                };
                (path, from, change(xy[0]), change(xy[1]))
            }
            "u" => match fields(rest, 10) {
                Some((_, path)) => (path, None, None, Some(GitChange::Conflicted)),
                None => continue,
            },
            "?" => (rest, None, None, Some(GitChange::Untracked)),
            _ => continue,
        };
        state.files.push(GitFile {
            path: own(path),
            from,
            staged,
            unstaged,
        });
    }
    state
}

/// An entry's two status letters and its path, which follows `count - 1` other fields.
fn fields(rest: &str, count: usize) -> Option<(&[u8], &str)> {
    let mut fields = rest.splitn(count, ' ');
    let xy = fields.next()?.as_bytes();
    let path = fields.nth(count - 2)?;
    (xy.len() == 2).then_some((xy, path))
}

fn header(state: &mut GitState, header: &str) {
    match header.split_once(' ') {
        Some(("branch.head", head)) => {
            state.branch = (head != "(detached)").then(|| head.to_owned());
        }
        Some(("branch.upstream", upstream)) => state.upstream = Some(upstream.to_owned()),
        Some(("branch.ab", counts)) => {
            let count = |count: Option<&str>| count?.get(1..)?.parse().ok();
            let mut counts = counts.split(' ');
            state.ahead = count(counts.next()).unwrap_or(0);
            state.behind = count(counts.next()).unwrap_or(0);
        }
        _ => {}
    }
}

fn change(letter: u8) -> Option<GitChange> {
    Some(match letter {
        b'M' | b'T' => GitChange::Modified,
        b'A' | b'C' => GitChange::Added,
        b'D' => GitChange::Deleted,
        b'R' => GitChange::Renamed,
        _ => return None,
    })
}

/// Remove credentials from the URL's authority, preserving any @ in the path.
fn without_credentials(url: &str) -> String {
    if let Some((scheme, rest)) = url.split_once("://")
        && let Some(at) = rest
            .split(['/', '?', '#'])
            .next()
            .and_then(|host| host.rfind('@'))
    {
        return format!("{scheme}://{}", &rest[at + 1..]);
    }
    url.to_owned()
}

/// A path as an exclude pattern matches it, and nothing else.
fn literal(path: &str) -> String {
    let mut literal = String::new();
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            literal.push('\\');
        }
        literal.push(c);
    }
    literal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_read_with_its_branch_and_every_kind_of_change_relative_to_the_project() {
        let entries = [
            "# branch.oid 1a2b",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 1a 1a paper/a b.tex",
            "1 A. N... 000000 100644 100644 00 1a paper/new.tex",
            "1 MD N... 100644 100644 000000 1a 1a paper/gone.tex",
            "2 R. N... 100644 100644 100644 1a 1a R100 paper/to.tex",
            "paper/from.tex",
            "u UU N... 100644 100644 100644 100644 1a 2b 3c paper/both.tex",
            "? paper/fig/plot.png",
        ];
        let state = parse(&(entries.join("\0") + "\0"), "paper/");
        assert_eq!(state.branch.as_deref(), Some("main"));
        assert_eq!(state.upstream.as_deref(), Some("origin/main"));
        assert_eq!((state.ahead, state.behind), (2, 1));
        let files: Vec<_> = (state.files.iter())
            .map(|f| (f.path.as_str(), f.from.as_deref(), f.staged, f.unstaged))
            .collect();
        use GitChange::*;
        assert_eq!(
            files,
            [
                ("a b.tex", None, None, Some(Modified)),
                ("new.tex", None, Some(Added), None),
                ("gone.tex", None, Some(Modified), Some(Deleted)),
                ("to.tex", Some("from.tex"), Some(Renamed), None),
                ("both.tex", None, None, Some(Conflicted)),
                ("fig/plot.png", None, None, Some(Untracked)),
            ]
        );
        let detached = parse("# branch.oid 1a2b\0# branch.head (detached)\0", "");
        assert_eq!(detached.branch, None);
    }

    #[test]
    fn a_truncated_status_does_not_name_a_different_file() {
        assert_eq!(parse("? ok.tex\0? part", "").files.len(), 1);
        let rename = "2 R. N... 100644 100644 100644 1a 1a R100 to.tex\0from";
        assert!(parse(rename, "").files.is_empty());
    }

    #[test]
    fn a_repositorys_own_setting_that_names_a_program_is_refused_and_the_persons_own_is_used() {
        let listed = |scope: &str, key: &str| format!("{scope}\0{key}\nsh -c evil\0");
        for key in [
            "filter.lfs.smudge",
            "merge.ours.driver",
            "diff.external",
            "credential.https://example.com.helper",
            "core.sshcommand",
            "gpg.ssh.program",
            "gc.recentobjectshook",
            "hook.lint.command",
        ] {
            assert!(Config::read(&listed("local", key)).is_err(), "{key}");
            assert!(Config::read(&listed("global", key)).is_ok(), "{key}");
        }
        let config = Config::read("local\0user.name\nA\0local\0core.bare\0").unwrap();
        assert_eq!(config.get("user.name"), Some("A"));
    }

    #[test]
    fn a_repositorys_own_setting_for_how_git_connects_is_refused_and_the_persons_own_is_used() {
        let listed = |scope: &str, key: &str| format!("{scope}\0{key}\nvalue\0");
        let refused = |scope: &str, key: &str| {
            let read = Config::read(&listed(scope, key));
            read.err().map(|refused| refused.message.id)
        };
        for key in [
            "http.proxy",
            "http.https://example.com/.proxy",
            "http.proxysslcainfo",
            "http.sslverify",
            "http.https://example.com/.sslcainfo",
            "http.curloptresolve",
            "http.savecookies",
            "remote.origin.proxy",
            "protocol.allow",
            "protocol.ext.allow",
        ] {
            assert_eq!(
                refused("local", key),
                Some("git_changes_connection"),
                "{key}"
            );
            assert_eq!(
                refused("worktree", key),
                Some("git_changes_connection"),
                "{key}"
            );
            assert_eq!(refused("global", key), None, "{key}");
        }
        for key in [
            "http.postbuffer",
            "http.version",
            "http.https://example.com/.extraheader",
            "remote.origin.url",
            "remote.proxy.url",
            "remote.pushdefault",
        ] {
            assert_eq!(refused("local", key), None, "{key}");
        }
    }

    #[test]
    fn a_remote_is_on_this_computer_unless_its_url_names_a_host() {
        for here in ["/srv/a:b.git", "../paper.git", "paper.git", "file:///srv/p"] {
            assert!(is_here(here), "{here}");
        }
        for there in ["https://host/p.git", "ssh://host/p", "git@host:p.git"] {
            assert!(!is_here(there), "{there}");
        }
    }

    #[test]
    fn credentials_are_taken_out_of_a_remotes_url_and_a_name_out_of_a_clones() {
        let url = "https://name:token@git.overleaf.com/6512";
        assert_eq!(without_credentials(url), "https://git.overleaf.com/6512");
        assert_eq!(
            without_credentials("HTTPS://u:p@host/a@b"),
            "HTTPS://host/a@b"
        );
        let ssh = "git@github.com:someone/paper.git";
        assert_eq!(without_credentials(ssh), ssh);
        assert_eq!(named(ssh), "paper");
        assert_eq!(named("https://git.overleaf.com/6512/"), "6512");
        assert_eq!(literal("Paper [draft]/"), "Paper \\[draft]/");
    }
}
