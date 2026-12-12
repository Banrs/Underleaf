//! The socket agents reach the app through. It is in a folder only the app's user can open, it is only there while
//! the user lets agents in, and the app checks each connection comes from the same user.

use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use texlocal_core::agents::AgentAccess;
use texlocal_core::session::Sessions;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::tools::{Hello, Tools};

/// The socket's name in the agents folder.
pub const SOCKET_FILE: &str = "mcp.sock";
/// Kept in the agents folder while agents may start the app, so the helper knows to.
pub const ALWAYS_FILE: &str = "always";

const HELLO_MAX: u64 = 64 << 10;
const HELLO_WAIT: Duration = Duration::from_secs(10);

/// The folder for the socket, in the app's state folder.
pub fn folder(state: &Path) -> PathBuf {
    state.join("agents")
}

fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions and can't fail.
    unsafe { libc::getuid() }
}

/// Makes the folder, or checks the one there is a folder the user owns, and lets no one else in.
fn private_folder(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != own_uid() {
        let why = format!("{} isn't a folder of this user's", dir.display());
        return Err(io::Error::new(ErrorKind::PermissionDenied, why));
    }
    if meta.mode() & 0o777 != 0o700 {
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Remove only a socket left behind by an app that ended.
fn remove_stale_socket(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
        && let Err(err) = std::os::unix::net::UnixStream::connect(path)
        && err.kind() == ErrorKind::ConnectionRefused
    {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// A bound socket, taken away when the app stops listening.
struct Bound {
    listener: UnixListener,
    path: PathBuf,
    file: fs::Metadata,
}

impl Bound {
    fn still_owns_path(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|now| {
            now.file_type().is_socket()
                && now.dev() == self.file.dev()
                && now.ino() == self.file.ino()
        })
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        if self.still_owns_path() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Update the marker only on settings changes, after checking the folder and acquiring the socket.
fn configure(dir: &Path, mut bound: Option<Bound>, mode: AgentAccess) -> io::Result<Option<Bound>> {
    if mode == AgentAccess::Never && !dir.exists() {
        return Ok(None);
    }
    private_folder(dir)?;
    bound = bound.filter(Bound::still_owns_path);
    if bound.is_none() {
        let path = dir.join(SOCKET_FILE);
        remove_stale_socket(&path)?;
        if mode != AgentAccess::Never {
            let listener = UnixListener::bind(&path)?;
            fs::set_permissions(&path, Permissions::from_mode(0o600))?;
            bound = Some(Bound {
                listener,
                file: path.symlink_metadata()?,
                path,
            });
        } else if path.exists() {
            // Another instance owns the marker.
            return Ok(None);
        }
    }
    let marker = dir.join(ALWAYS_FILE);
    if mode == AgentAccess::Always {
        let _ = fs::File::create_new(marker);
    } else {
        let _ = fs::remove_file(marker);
    }
    Ok(bound.filter(|_| mode != AgentAccess::Never))
}

/// Starts listening for agents in the folder whenever the app's settings let them in, until the runtime ends. Call
/// it inside the runtime the sessions run in.
pub fn start(sessions: Arc<Sessions>, dir: PathBuf) {
    tokio::spawn(listen(sessions, dir));
}

async fn listen(sessions: Arc<Sessions>, dir: PathBuf) {
    let started = Instant::now();
    let mut access = sessions.service().agent_access();
    access.mark_changed();
    let mut bound: Option<Bound> = None;
    loop {
        let accept = async {
            match &bound {
                Some(bound) => bound.listener.accept().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            accepted = accept => match accepted {
                Ok((stream, _)) => drop(tokio::spawn(connect(Arc::clone(&sessions), stream, started))),
                // Out of file descriptors, say: wait rather than spin.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            changed = access.changed() => {
                if changed.is_err() {
                    return;
                }
                let mode = *access.borrow_and_update();
                bound = configure(&dir, bound, mode).unwrap_or_else(|err| {
                    eprintln!("texlocal: agents can't connect: {err}");
                    None
                });
            },
        }
    }
}

/// Whether a connection's peer may use the app: only the app's own user may.
pub(crate) fn peer_allowed(peer: Option<u32>, own: u32) -> bool {
    peer == Some(own)
}

async fn connect(sessions: Arc<Sessions>, stream: UnixStream, started: Instant) {
    let peer = stream.peer_cred().ok().map(|cred| cred.uid());
    if !peer_allowed(peer, own_uid()) {
        return;
    }
    let service = sessions.service();
    let mut access = service.agent_access();
    let serve = async {
        let (read, write) = stream.into_split();
        let mut read = BufReader::new(read);
        let Ok(Ok(hello)) = tokio::time::timeout(HELLO_WAIT, hello(&mut read)).await else {
            return;
        };
        let agent = service.connect_agent(&hello.program);
        let tools = Tools::new(Arc::clone(&sessions), agent, hello, started);
        if let Ok(running) = tools.serve((read, write)).await {
            let _ = running.waiting().await;
        }
    };
    // Turning agents off ends the connection, as does the app ending.
    tokio::select! {
        biased;
        _ = access.wait_for(|access| *access == AgentAccess::Never) => {}
        () = serve => {}
    }
}

/// Reads the line the helper starts with, saying who started it and where.
async fn hello(read: &mut BufReader<tokio::net::unix::OwnedReadHalf>) -> io::Result<Hello> {
    let mut line = Vec::new();
    read.take(HELLO_MAX).read_until(b'\n', &mut line).await?;
    if !line.ends_with(b"\n") {
        return Err(io::Error::other("incomplete helper greeting"));
    }
    let hello: Hello = serde_json::from_slice(&line).map_err(io::Error::other)?;
    match hello.texlocal {
        1 => Ok(hello),
        _ => Err(io::Error::other("an unknown helper")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_apps_own_user_is_let_in() {
        assert!(peer_allowed(Some(501), 501));
        assert!(!peer_allowed(Some(502), 501));
        assert!(!peer_allowed(Some(0), 501));
        assert!(!peer_allowed(None, 501));
    }

    #[tokio::test]
    async fn never_clears_the_launch_marker_even_if_a_crash_left_a_socket() {
        let state = tempfile::tempdir().unwrap();
        let dir = folder(state.path());
        fs::create_dir(&dir).unwrap();
        let path = dir.join(SOCKET_FILE);
        let marker = dir.join(ALWAYS_FILE);
        fs::write(&marker, "").unwrap();
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        configure(&dir, None, AgentAccess::Never).unwrap();
        assert!(!marker.exists() && !path.exists());
    }

    #[tokio::test]
    async fn only_a_stale_socket_is_replaced_and_only_its_owner_changes_the_marker() {
        let state = tempfile::tempdir().unwrap();
        let dir = folder(state.path());
        DirBuilder::new().mode(0o755).create(&dir).unwrap();
        let path = dir.join(SOCKET_FILE);
        let marker = dir.join(ALWAYS_FILE);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let live = configure(&dir, None, AgentAccess::Always).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let refused = configure(&dir, None, AgentAccess::WhileOpen).err().unwrap();
        assert_eq!(refused.kind(), ErrorKind::AddrInUse);
        configure(&dir, None, AgentAccess::Never).unwrap();
        assert!(marker.exists());
        configure(&dir, live, AgentAccess::Never).unwrap();
        assert!(!marker.exists() && !path.exists());
        let first = configure(&dir, None, AgentAccess::WhileOpen).unwrap();
        fs::rename(&path, dir.join("previous.sock")).unwrap();
        let replacement = configure(&dir, None, AgentAccess::Always).unwrap();
        configure(&dir, first, AgentAccess::Never).unwrap();
        assert!(marker.exists() && path.exists());
        drop(replacement);
        fs::write(&path, "not a socket").unwrap();
        assert!(configure(&dir, None, AgentAccess::Always).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "not a socket");
    }

    #[tokio::test]
    async fn a_linked_folder_or_marker_leaves_its_target_untouched() {
        let state = tempfile::tempdir().unwrap();
        let target = state.path().join(ALWAYS_FILE);
        fs::write(&target, "keep").unwrap();
        let dir = folder(state.path());
        std::os::unix::fs::symlink(state.path(), &dir).unwrap();
        for mode in [AgentAccess::Always, AgentAccess::Never] {
            let refused = configure(&dir, None, mode).err().unwrap();
            assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
        }
        fs::remove_file(&dir).unwrap();
        fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(ALWAYS_FILE)).unwrap();
        configure(&dir, None, AgentAccess::Always).unwrap();
        assert_eq!(fs::read_to_string(target).unwrap(), "keep");
    }

    #[tokio::test]
    async fn a_partial_greeting_is_refused_even_if_it_ends_at_valid_json() {
        use tokio::io::AsyncWriteExt;
        let (mut client, server) = UnixStream::pair().unwrap();
        client.write_all(br#"{"texlocal":1}"#).await.unwrap();
        drop(client);
        let (read, _write) = server.into_split();
        assert!(hello(&mut BufReader::new(read)).await.is_err());
    }
}
