//! Typed errors for `sheprd-acp daemon`.

use std::{io, path::PathBuf};

/// Daemon module result alias.
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("daemon is already running{}", pid.map(|p| format!(" (pid {p})")).unwrap_or_default())]
    AlreadyRunning { pid: Option<u32> },
    #[error("could not listen on daemon socket {}: {source}", path.display())]
    Bind {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("could not start detached chat worker: {source}")]
    ChatLaunch {
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    ChatProtocol(#[from] sheprd_chat_protocol::Error),
    #[error(transparent)]
    Core(#[from] sheprd_daemon::Error),
    #[error("daemon handshake failed: {0}")]
    Handshake(String),
    #[error("PTY holder protocol error: {0}")]
    HolderProtocol(String),
    #[error("daemon I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("daemon is not running")]
    NotRunning,
    #[error(transparent)]
    PrivateFile(#[from] sheprd_client::private_file::Error),
    #[error("could not start detached PTY holder: {source}")]
    PtyLaunch {
        #[source]
        source: io::Error,
    },
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    #[error("service manager `{command}` failed (status: {status:?}): {stderr}")]
    ServiceCommand {
        command: &'static str,
        status: Option<i32>,
        stderr: String,
    },
    #[cfg_attr(
        any(target_os = "linux", target_os = "macos", windows),
        allow(dead_code)
    )]
    #[error("user service installation is not supported on this platform yet")]
    ServiceUnsupportedPlatform,
    #[error("timed out waiting for `sheprd-acp daemon` to become ready")]
    StartTimeout,
    #[error("timed out waiting for `sheprd-acp daemon` to stop")]
    StopTimeout,
    // keep-sorted end
}
