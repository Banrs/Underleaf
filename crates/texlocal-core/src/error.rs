use std::fmt;
use std::io;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use texlocal_latex::message::Message;

use crate::messages;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    Invalid,
    Denied,
    NotFound,
    Conflict,
    Unavailable,
    Internal,
}

/// What the core answers with, or its error.
pub(crate) type Result<T, E = CoreError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct CoreError {
    pub kind: ErrorKind,
    pub message: Message,
}

impl CoreError {
    pub(crate) fn new(kind: ErrorKind, message: Message) -> Self {
        Self { kind, message }
    }
    pub fn bad_request(message: Message) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }
    pub fn not_found(message: Message) -> Self {
        Self::new(ErrorKind::NotFound, message)
    }
    pub fn denied(message: Message) -> Self {
        Self::new(ErrorKind::Denied, message)
    }
    pub fn conflict(message: Message) -> Self {
        Self::new(ErrorKind::Conflict, message)
    }
    pub(crate) fn unavailable(message: Message) -> Self {
        Self::new(ErrorKind::Unavailable, message)
    }
    pub fn internal(message: Message) -> Self {
        Self::new(ErrorKind::Internal, message)
    }

    /// An error no message of ours is for, in its own words.
    pub(crate) fn unexpected(err: impl fmt::Display) -> Self {
        Self::internal(messages::unexpected(err))
    }

    pub(crate) fn at(path: &Path) -> impl FnOnce(io::Error) -> Self + '_ {
        move |err| {
            let Self { kind, message } = Self::from(err);
            Self::new(kind, messages::at_path(path.display(), message))
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for CoreError {}

impl From<io::Error> for CoreError {
    fn from(err: io::Error) -> Self {
        let kind = match err.kind() {
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::PermissionDenied => ErrorKind::Denied,
            io::ErrorKind::AlreadyExists => ErrorKind::Conflict,
            _ => ErrorKind::Internal,
        };
        let text = err.to_string();
        let words = text
            .split_once(" (os error ")
            .map_or(text.as_str(), |(words, _)| words);
        Self::new(kind, messages::io_error(words))
    }
}

impl From<zip::result::ZipError> for CoreError {
    fn from(err: zip::result::ZipError) -> Self {
        match err {
            zip::result::ZipError::Io(err) => err.into(),
            other => Self::bad_request(messages::unexpected(other)),
        }
    }
}
