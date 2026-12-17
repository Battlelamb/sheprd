//! Typed errors for PTY hosting, detached `pty-holder` processes, and boot revival.

use std::{io, path::PathBuf};

/// Crate-local PTY result alias defaulting to [`Error`].
pub(crate) type Result<T, E = Error> = std::result::Result<T, E>;

/// Typed failures for PTY host operations, holder endpoints, and revival.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[cfg_attr(not(unix), allow(dead_code))]
    #[error("a live pty-holder is already listening at {}", path.display())]
    AlreadyListening { path: PathBuf },
    #[error("could not bind pty-holder endpoint at {}", path.display())]
    Bind {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not connect to pty-holder at {}", path.display())]
    Connect {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Daemon(#[from] sheprd_daemon::Error),
    #[error("detached pty-holder exited before becoming ready (status: {status:?})")]
    HolderExitedEarly { status: Option<i32> },
    #[error("timed out waiting for detached pty-holder at {}", path.display())]
    HolderReadyTimeout { path: PathBuf },
    #[cfg_attr(not(unix), allow(dead_code))]
    #[error("invalid signal number: {sig}")]
    InvalidSignal { sig: i32 },
    #[error("PTY I/O failed")]
    Io(#[from] io::Error),
    #[error("pty-holder closed the connection before sending HolderHello")]
    MissingHello,
    #[error("could not locate the current executable to spawn a detached pty-holder")]
    NoBinary(#[source] io::Error),
    #[error("could not start PTY command `{program}`")]
    Spawn {
        program: String,
        #[source]
        source: io::Error,
    },
    #[allow(dead_code)]
    #[error("native PTY hosting is not supported on this platform yet")]
    UnsupportedPlatform,
    // keep-sorted end
}
