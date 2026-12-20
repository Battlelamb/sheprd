//! Typed errors for SSH connection, host key verification, authentication,
//! and remote Sheprd installation.

use thiserror::Error;

/// Result alias for `sheprd-ssh`.
pub type Result<T> = std::result::Result<T, Error>;

/// Failure modes surfaced across the FFI boundary as structured error kinds.
#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid SSH target: {0}")]
    InvalidTarget(String),
    #[error("invalid SSH credentials: {0}")]
    InvalidAuth(String),
    #[error("private key requires a passphrase")]
    KeyNeedsPassphrase,
    #[error("invalid private key or wrong passphrase: {0}")]
    InvalidKey(String),
    #[error("host key changed for {host}: expected {expected}, got {actual}")]
    HostKeyMismatch {
        host: String,
        expected: String,
        actual: String,
    },
    #[error("authentication failed for {user}@{host}")]
    AuthFailed { user: String, host: String },
    #[error("connection timed out")]
    Timeout,
    #[error("could not connect to {host}:{port}: {message}")]
    Connect {
        host: String,
        port: u16,
        message: String,
    },
    #[error("unsupported remote platform: {0}")]
    UnsupportedPlatform(String),
    #[error("remote command failed: {0}")]
    RemoteFailed(String),
    #[error("installation cancelled")]
    Cancelled,
    #[error("SSH install job not found")]
    JobNotFound,
    #[error("too many SSH installations running at once")]
    TooManyJobs,
    #[error("internal SSH runtime error: {0}")]
    Internal(String),
}

impl Error {
    /// Machine-readable error code for iOS and Android clients.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidTarget(_) => "invalid_target",
            Self::InvalidAuth(_) => "invalid_auth",
            Self::KeyNeedsPassphrase => "key_needs_passphrase",
            Self::InvalidKey(_) => "invalid_key",
            Self::HostKeyMismatch { .. } => "host_key_mismatch",
            Self::AuthFailed { .. } => "auth_failed",
            Self::Timeout => "timeout",
            Self::Connect { .. } => "connect",
            Self::UnsupportedPlatform(_) => "unsupported_platform",
            Self::RemoteFailed(_) => "remote_failed",
            Self::Cancelled => "cancelled",
            Self::JobNotFound => "job_not_found",
            Self::TooManyJobs => "too_many_jobs",
            Self::Internal(_) => "internal",
        }
    }
}
