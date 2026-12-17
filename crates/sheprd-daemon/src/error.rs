//! Typed errors for `sheprd-daemon`.

use std::{io, path::PathBuf};

/// Crate-wide result alias defaulting to [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Typed failure modes across boot detection, paths, wire framing, storage,
/// and scrollback logs.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("boot ID command exited unsuccessfully (status: {status:?})")]
    BootIdCommand { status: Option<i32> },
    #[error("boot ID lookup is not supported on this platform")]
    BootIdUnsupported,
    #[error(transparent)]
    ChatProtocol(#[from] sheprd_chat_protocol::Error),
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("daemon connection closed")]
    Disconnected,
    #[error("received an empty wire frame")]
    EmptyFrame,
    #[error("wire frame length {len} exceeds the maximum allowed size")]
    FrameLimit { len: usize },
    #[error("invalid boot ID")]
    InvalidBootId,
    #[error("invalid wire frame tag: 0x{0:02x}")]
    InvalidFrameTag(u8),
    #[error("invalid path component `{value}`: {reason}")]
    InvalidPathComponent { value: String, reason: &'static str },
    #[error("invalid ring-log segment size: {bytes} bytes")]
    InvalidSegmentSize { bytes: u64 },
    #[error("invalid persisted {field} value: `{value}`")]
    InvalidState { field: &'static str, value: String },
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Mux(#[from] sheprd_chat_protocol::mux::Error),
    #[error("database schema version {found} is newer than supported version {known}")]
    NewerSchema { found: i64, known: i64 },
    #[error("{} is not a private directory owned by this user", path.display())]
    NotPrivateDir { path: PathBuf },
    #[error(transparent)]
    PrivateFile(#[from] sheprd_client::private_file::Error),
    #[cfg(windows)]
    #[error("Windows registry {operation} failed: {source}")]
    Registry {
        operation: &'static str,
        #[source]
        source: windows_result::Error,
    },
    #[error("daemon rejected request ({code:?}): {message}")]
    Rpc {
        code: crate::protocol::RpcErrorCode,
        message: String,
    },
    #[error(transparent)]
    Session(#[from] sheprd_session::Error),
    #[error(
        "Unix socket path {} is {len} bytes (maximum supported length is {max} bytes)",
        path.display()
    )]
    SocketPathTooLong {
        path: PathBuf,
        len: usize,
        max: usize,
    },
    #[error(transparent)]
    Spaces(#[from] sheprd_session::spaces::Error),
    #[error("could not determine a private daemon state directory from the environment")]
    StateDirUnavailable,
    #[error(transparent)]
    Terminal(#[from] sheprd_terminal::Error),
    #[error(transparent)]
    TerminalBackend(#[from] sheprd_backend::Error),
    #[error("timed out waiting for daemon response")]
    Timeout,
    #[error("wire frame was truncated before its expected payload length")]
    TruncatedFrame,
    #[error("unexpected reply payload from daemon")]
    UnexpectedReply,
    #[error("unsupported protocol version {found} (supported: {supported})")]
    UnsupportedProtocolVersion { found: u32, supported: u32 },
    // keep-sorted end
}
