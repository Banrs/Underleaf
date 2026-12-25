use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use crate::tex::find_tool;
use crate::{lock, sys};

pub(crate) const MAX_OUTPUT: u64 = 1_000_000;
const DRAIN_GRACE: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Held {
    group: Option<sys::Group>,
    killed: bool,
}

#[derive(Clone, Default)]
pub struct Tree(Arc<Mutex<Held>>);

#[derive(Default)]
pub(crate) struct Processes(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    quit: bool,
    last: u64,
    owners: HashSet<u64>,
    trees: Vec<(Option<u64>, Weak<Mutex<Held>>)>,
}

impl Processes {
    pub(crate) fn owner(&self) -> u64 {
        let mut registry = lock(&self.0);
        registry.last += 1;
        let owner = registry.last;
        registry.owners.insert(owner);
        owner
    }

    pub(crate) fn spawn(
        &self,
        owner: Option<u64>,
        command: &mut Command,
    ) -> io::Result<(Child, Tree)> {
        let mut registry = lock(&self.0);
        if registry.quit || owner.is_some_and(|owner| !registry.owners.contains(&owner)) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let (child, tree) = Tree::spawn(command)?;
        registry.trees.retain(|(_, tree)| tree.strong_count() > 0);
        registry.trees.push((owner, Arc::downgrade(&tree.0)));
        Ok((child, tree))
    }

    pub(crate) fn kill_all(&self) {
        let mut registry = lock(&self.0);
        registry.quit = true;
        registry.kill(|_| true);
    }

    pub(crate) fn end(&self, owner: u64) {
        let mut registry = lock(&self.0);
        registry.owners.remove(&owner);
        registry.kill(|of| of == Some(owner));
    }

    pub(crate) fn quit(&self) -> bool {
        lock(&self.0).quit
    }
}

impl Registry {
    fn kill(&self, chosen: impl Fn(Option<u64>) -> bool) {
        for (owner, tree) in &self.trees {
            if chosen(*owner)
                && let Some(tree) = tree.upgrade()
            {
                Tree(tree).kill();
            }
        }
    }
}

impl Tree {
    fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        let (child, group) = sys::spawn_group(command)?;
        let tree = Self::default();
        lock(&tree.0).group = Some(group);
        Ok((child, tree))
    }

    pub(crate) fn kill(&self) {
        let mut held = lock(&self.0);
        if let Some(group) = &held.group {
            sys::kill_group(group);
            held.killed = true;
        }
    }

    pub(crate) fn killed(&self) -> bool {
        lock(&self.0).killed
    }

    pub(crate) async fn ended(&self, child: &mut Child) -> io::Result<ExitStatus> {
        let pid = child.id().expect("not reaped yet");
        let _ = tokio::task::spawn_blocking(move || sys::wait_exited(pid)).await;
        if let Some(group) = lock(&self.0).group.take() {
            sys::kill_group(&group);
        }
        child.wait().await
    }
}

pub(crate) fn command(program: &str, cwd: Option<&Path>, path_env: &str) -> io::Result<Command> {
    let program = find_tool(program, path_env).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{program} is not on the PATH"),
        )
    })?;
    let mut cmd = tool(&program, path_env);
    cmd.env("max_print_line", "10000");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    Ok(cmd)
}

pub(crate) fn tool(program: &Path, path_env: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("PATH", path_env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    sys::default_signals(&mut cmd);
    cmd
}

/// What a program TeXLocal runs is run with: the processes it is counted among, the session it ends with, if it has
/// one, and its PATH.
#[derive(Clone, Default)]
pub(crate) struct Tools {
    pub processes: Arc<Processes>,
    pub owner: Option<u64>,
    pub path: String,
}

impl Tools {
    pub fn find(&self, program: &str) -> Option<PathBuf> {
        find_tool(program, &self.path)
    }

    pub fn command(&self, program: impl AsRef<Path>) -> Command {
        tool(program.as_ref(), &self.path)
    }

    /// Runs a command, answering with its code, its output and then its errors, and whether it was stopped for
    /// taking longer than `timeout`.
    pub async fn run(
        &self,
        command: Command,
        timeout: Duration,
    ) -> io::Result<(i32, String, bool)> {
        let ran = self.run_apart(command, Some(timeout)).await?;
        Ok(ran.joined())
    }

    /// Runs a command as `run` does, keeping what it printed to its errors apart.
    pub async fn run_apart(
        &self,
        mut command: Command,
        timeout: Option<Duration>,
    ) -> io::Result<Ran> {
        let (mut child, tree) = self.processes.spawn(self.owner, &mut command)?;
        Ok(output(&mut child, &tree, timeout).await)
    }
}

async fn read_capped(reader: Option<impl AsyncRead + Unpin>, kept: &mut Vec<u8>) {
    let Some(mut reader) = reader else {
        return;
    };
    let read = (&mut reader).take(MAX_OUTPUT).read_to_end(kept).await;
    if read.is_ok() {
        let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
    }
}

/// What a run printed, its output apart from its errors, each capped.
pub(crate) struct Ran {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub timed_out: bool,
}

impl Ran {
    fn joined(mut self) -> (i32, String, bool) {
        self.out.append(&mut self.err);
        (self.code, crate::lossy_string(self.out), self.timed_out)
    }
}

pub(crate) async fn drive(
    child: &mut Child,
    tree: &Tree,
    timeout: Option<Duration>,
) -> (i32, String, bool) {
    output(child, tree, timeout).await.joined()
}

async fn output(child: &mut Child, tree: &Tree, timeout: Option<Duration>) -> Ran {
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (status, timed_out) = {
        let readers = async {
            tokio::join!(read_capped(stdout, &mut out), read_capped(stderr, &mut err));
        };
        let wait = async {
            let limit = timeout.unwrap_or(Duration::MAX);
            match tokio::time::timeout(limit, tree.ended(child)).await {
                Ok(status) => (status.ok(), false),
                Err(_) => {
                    tree.kill();
                    (tree.ended(child).await.ok(), true)
                }
            }
        };
        tokio::pin!(readers, wait);
        tokio::select! {
            status = &mut wait => {
                let _ = tokio::time::timeout(DRAIN_GRACE, readers).await;
                status
            }
            () = &mut readers => wait.await,
        }
    };
    let code = status.and_then(|s| s.code()).unwrap_or(-1);
    Ran {
        code,
        out,
        err,
        timed_out,
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    async fn sh(script: &str, timeout: Option<Duration>) -> (i32, String, bool) {
        let mut command = command("sh", None, "/bin").unwrap();
        let (mut child, tree) = Tree::spawn(command.args(["-c", script])).unwrap();
        drive(&mut child, &tree, timeout).await
    }

    #[tokio::test]
    async fn a_run_gives_its_code_and_output_then_errors_and_is_stopped_at_its_timeout() {
        let script = "echo out; echo err >&2; exit 3";
        assert_eq!(sh(script, None).await, (3, "out\nerr\n".into(), false));
        let script = "echo out; echo err >&2; sleep 30";
        let timeout = Some(Duration::from_secs(1));
        assert_eq!(sh(script, timeout).await, (-1, "out\nerr\n".into(), true));
    }

    #[tokio::test]
    async fn a_sessions_children_end_with_it_and_no_others() {
        let processes = Processes::default();
        let sleep = || {
            let mut command = command("sleep", None, "/bin").unwrap();
            command.arg("30");
            command
        };
        let (session, other) = (processes.owner(), processes.owner());
        let (mut ended, _ended) = processes.spawn(Some(session), &mut sleep()).unwrap();
        let (mut other, _other) = processes.spawn(Some(other), &mut sleep()).unwrap();
        processes.end(session);
        assert_eq!(ended.wait().await.unwrap().signal(), Some(9));
        assert!(processes.spawn(Some(session), &mut sleep()).is_err());
        let still = tokio::time::timeout(Duration::from_millis(200), other.wait()).await;
        assert!(still.is_err(), "another session's child ended too");
    }
}
