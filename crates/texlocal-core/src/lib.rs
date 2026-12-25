pub mod agents;
mod atomic;
mod changes;
mod citations;
mod compile;
mod convert;
mod curl;
mod error;
mod events;
mod git;
mod import;
pub mod messages;
mod packages;
mod pageimage;
mod pandoc;
mod paths;
mod process;
mod projects;
pub mod protocol;
mod release;
pub mod service;
pub mod session;
mod settings;
mod stamp;
mod synctex;
mod sys;
#[cfg(test)]
mod testing;
mod tex;
mod texpresso;
mod tinytex;
mod update;
mod zipchanges;
mod zipexport;

pub(crate) use error::Result;
pub use error::{CoreError, ErrorKind};
pub use events::Answered;

pub(crate) const BUILD_DIR: &str = "build";
pub(crate) const SETTINGS_FILE: &str = ".texlocal.json";
pub(crate) const HISTORY_DIR: &str = ".texlocal-history";
/// Begins the names of what the app leaves in a project, which exports and copies leave out.
pub(crate) const LITTER: &str = ".texlocal-";

pub(crate) fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What there is, or nothing when no file or folder is there.
pub(crate) fn if_there<T>(result: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match result {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

pub(crate) fn tail(text: &str, max: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(max))..]
}

pub(crate) fn lf(text: String) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    }
}

pub(crate) fn newline(text: &str) -> &'static str {
    let Some(at) = text.find(['\r', '\n']) else {
        return "\n";
    };
    match &text.as_bytes()[at..] {
        [b'\r', b'\n', ..] => "\r\n",
        [b'\r', ..] => "\r",
        _ => "\n",
    }
}

pub(crate) fn lossy_string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

/// The text of a file's bytes, with its line endings made LF.
pub(crate) fn file_text(bytes: Vec<u8>) -> String {
    lf(lossy_string(bytes))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
