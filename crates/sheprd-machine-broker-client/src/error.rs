//! Typed errors for the machine broker protocol and client.

use crate::protocol::ErrorCode;
use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("guest agent error: {0}")]
    Agent(#[from] sheprd_machine_protocol::Error),
    #[error("{code}: {message}")]
    Broker { code: ErrorCode, message: String },
    #[error("invalid broker owner: {0}")]
    InvalidOwner(&'static str),
    #[error("broker I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid broker JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cannot determine Sheprd state directory (HOME is not set)")]
    NoStateDir,
    #[error("unexpected broker reply: {0}")]
    Protocol(&'static str),
    #[error("broker frame of {size} bytes exceeds the {limit}-byte limit")]
    TooLarge { size: usize, limit: usize },
    #[error("machine broker unavailable at {}: {source}", path.display())]
    Unavailable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("machine broker local sockets are only supported on Unix")]
    Unsupported,
    #[error("machine broker socket at {} is owned by another user", path.display())]
    UntrustedPeer { path: PathBuf },
    // keep-sorted end
}

impl Error {
    /// Returns the typed broker refusal code when this failure came from the
    /// broker itself.
    pub fn broker_code(&self) -> Option<ErrorCode> {
        match self {
            Self::Broker { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Whether the broker preempted this client's lease (for example, because a
    /// human took over the machine).
    pub fn is_preempted(&self) -> bool {
        self.broker_code() == Some(ErrorCode::Preempted)
    }

    /// Whether a person is using the machine for now, and the lease still
    /// stands.
    pub fn is_paused(&self) -> bool {
        self.broker_code() == Some(ErrorCode::Paused)
    }
}
