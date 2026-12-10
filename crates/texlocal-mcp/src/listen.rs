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
use tokio::sync::watch;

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

/// Listens at the path, replacing a socket an app that ended left behind but not one an app is listening on.
fn bind(path: &Path) -> io::Result<UnixListener> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            if std::os::unix::net::UnixStream::connect(path).is_ok() {
                let why = format!("another app is listening at {}", path.display());
                return Err(io::Error::new(ErrorKind::AddrInUse, why));
            }
            fs::remove_file(path)?;
        }
        Ok(_) => fs::remove_file(path)?,
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// A bound socket, taken away when the app stops listening.
struct Bound {
    listener: UnixListener,
    path: PathBuf,
}

impl Drop for Bound {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn set_always(dir: &Path, always: bool) {
    let marker = dir.join(ALWAYS_FILE);
    let _ = if always {
        fs::write(marker, "")
    } else {
        fs::remove_file(marker)
    };
}

/// Starts listening for agents in the folder whenever the app's settings let them in, until the runtime ends. Call
/// it inside the runtime the sessions run in.
pub fn start(sessions: Arc<Sessions>, dir: PathBuf) {
    tokio::spawn(listen(sessions, dir));
}

async fn listen(sessions: Arc<Sessions>, dir: PathBuf) {
    let started = Instant::now();
    let mut access = sessions.service().agent_access();
    let path = dir.join(SOCKET_FILE);
    loop {
        let now = *access.borrow_and_update();
        let bound = if now == AgentAccess::Never {
            let _ = fs::remove_file(&path);
            None
        } else {
            match private_folder(&dir).and_then(|()| bind(&path)) {
                Ok(listener) => Some(Bound {
                    listener,
                    path: path.clone(),
                }),
                Err(err) => {
                    eprintln!("texlocal: agents can't connect: {err}");
                    None
                }
            }
        };
        if dir.is_dir() {
            set_always(&dir, now == AgentAccess::Always);
        }
        let Some(bound) = bound else {
            if access.changed().await.is_err() {
                return;
            }
            continue;
        };
        loop {
            tokio::select! {
                accepted = bound.listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => drop(tokio::spawn(connect(Arc::clone(&sessions), stream, started))),
                        // Out of file descriptors, say: wait rather than spin.
                        Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                    }
                }
                changed = access.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let now = *access.borrow();
                    if now == AgentAccess::Never {
                        break;
                    }
                    set_always(&dir, now == AgentAccess::Always);
                }
            }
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
    let (read, write) = stream.into_split();
    let mut read = BufReader::new(read);
    let Ok(Ok(hello)) = tokio::time::timeout(HELLO_WAIT, hello(&mut read)).await else {
        return;
    };
    let service = sessions.service();
    let mut access = service.agent_access();
    let agent = service.connect_agent(&hello.program);
    let tools = Tools::new(Arc::clone(&sessions), agent, hello, started);
    let refused = |access: &watch::Receiver<AgentAccess>| *access.borrow() == AgentAccess::Never;
    let never = async {
        while !refused(&access) {
            if access.changed().await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = serve(tools, read, write) => {}
        () = never => {}
    }
}

async fn serve(
    tools: Tools,
    read: BufReader<tokio::net::unix::OwnedReadHalf>,
    write: tokio::net::unix::OwnedWriteHalf,
) {
    if let Ok(running) = tools.serve((read, write)).await {
        let _ = running.waiting().await;
    }
}

/// Reads the line the helper starts with, saying who started it and where.
async fn hello(read: &mut BufReader<tokio::net::unix::OwnedReadHalf>) -> io::Result<Hello> {
    let mut line = Vec::new();
    (&mut *read)
        .take(HELLO_MAX)
        .read_until(b'\n', &mut line)
        .await?;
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

    #[test]
    fn the_folder_is_made_private_and_a_stale_socket_is_replaced_but_a_live_one_kept() {
        let state = tempfile::tempdir().unwrap();
        let dir = folder(state.path());
        DirBuilder::new().mode(0o755).create(&dir).unwrap();
        private_folder(&dir).unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);

        let path = dir.join(SOCKET_FILE);
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let live = bind(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(bind(&path).unwrap_err().kind(), ErrorKind::AddrInUse);
        drop(live);
        fs::remove_file(&path).unwrap();
        fs::write(&path, "not a socket").unwrap();
        bind(&path).unwrap();
    }

    #[test]
    fn a_folder_that_is_a_link_is_refused() {
        let state = tempfile::tempdir().unwrap();
        let elsewhere = state.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder(state.path())).unwrap();
        let refused = private_folder(&folder(state.path())).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
    }
}
