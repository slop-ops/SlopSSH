//! Errors shared by transfers and the editor.

use serde::{Deserialize, Serialize};

/// Machine-readable reason, so the UI can offer the right recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    /// The destination exists and overwriting it was not approved.
    Exists,
    /// The destination changed after it was inspected.
    Changed,
    /// The source changed while it was being copied.
    SourceChanged,
    /// The server cannot replace an existing file in one step.
    NoAtomicReplace,
    /// The source or destination is not something that can be copied.
    Unsupported,
    NotFound,
    Permission,
    /// The connection died or stopped answering.
    Lost,
    /// The connection died during the final rename.
    CommitUnknown,
    Cancelled,
    /// The user chose to skip an existing destination.
    Skipped,
    Other,
}

#[derive(Debug, Clone, thiserror::Error, Serialize)]
#[error("{message}")]
pub struct TransferError {
    pub kind: ErrorKind,
    pub message: String,
}

impl TransferError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn other(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Other, message)
    }

    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "Cancelled")
    }

    /// Prefixes the message with what was being done.
    pub fn context(mut self, context: impl std::fmt::Display) -> Self {
        self.message = format!("{context}: {}", self.message);
        self
    }

    /// Converts a local I/O error.
    pub fn io(context: impl std::fmt::Display, error: std::io::Error) -> Self {
        let kind = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            std::io::ErrorKind::PermissionDenied => ErrorKind::Permission,
            std::io::ErrorKind::AlreadyExists => ErrorKind::Exists,
            _ => ErrorKind::Other,
        };
        Self::new(kind, format!("{context}: {error}"))
    }
}
