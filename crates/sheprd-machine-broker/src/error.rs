//! Typed errors for `sheprd-machine-broker`.

use sheprd_machine_broker_client::protocol::ErrorCode;
use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("guest agent refused: {message}")]
    AgentRefused { message: String },
    #[error("guest reply: {0}")]
    AgentReply(#[from] sheprd_machine_protocol::Error),
    #[error("guest agent unreachable for {machine}: {reason}")]
    AgentUnreachable { machine: String, reason: String },
    #[error("machine or image already exists: {0}")]
    AlreadyExists(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    CapacityFull(String),
    #[error("broker client error: {0}")]
    Client(#[from] sheprd_machine_broker_client::Error),
    #[error("machine history: {0}")]
    History(#[from] rusqlite::Error),
    #[error("host machine error: {0}")]
    Host(#[from] sheprd_machine_host::Error),
    #[error("internal broker error: {0}")]
    Internal(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("broker I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("lease expired or unknown")]
    LeaseExpired,
    #[error("machine is not running: {0}")]
    MachineNotRunning(String),
    #[error("machine must be stopped first: {0}")]
    MachineRunning(String),
    #[error("not found: {0}")]
    NotFound(String),
    /// A person took the machine over and the caller's lease waits for them.
    #[error("{0}")]
    Paused(String),
    /// The caller asked for a person, who has not finished.
    #[error("VM is paused for human control")]
    PausedOnRequest,
    #[error("lease was preempted: {0}")]
    Preempted(String),
    #[error("OS randomness unavailable: {0}")]
    Randomness(String),
    #[error("broker socket already in use at {}", path.display())]
    SocketInUse { path: PathBuf },
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    // keep-sorted end
}

impl Error {
    /// Maps an internal broker error onto the wire [`ErrorCode`] and message.
    pub fn to_wire(&self) -> (ErrorCode, String) {
        let code = match self {
            Self::AgentRefused { .. } | Self::AgentReply(_) => ErrorCode::AgentRefused,
            Self::AgentUnreachable { .. } => ErrorCode::AgentUnreachable,
            Self::AlreadyExists(_) => ErrorCode::AlreadyExists,
            Self::Busy(_) => ErrorCode::Busy,
            Self::CapacityFull(_) => ErrorCode::CapacityFull,
            Self::Client(client) => client.broker_code().unwrap_or(ErrorCode::Internal),
            Self::Host(host) => match host {
                sheprd_machine_host::Error::Cpus { .. }
                | sheprd_machine_host::Error::Memory { .. }
                | sheprd_machine_host::Error::InvalidDisplay
                | sheprd_machine_host::Error::InvalidName => ErrorCode::InvalidRequest,
                sheprd_machine_host::Error::NotInstalled(_)
                | sheprd_machine_host::Error::ImageNotFound(_) => ErrorCode::NotFound,
                sheprd_machine_host::Error::Exists(_) => ErrorCode::AlreadyExists,
                sheprd_machine_host::Error::Suspended(_) => ErrorCode::MachineRunning,
                sheprd_machine_host::Error::Unsupported => ErrorCode::Unsupported,
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                sheprd_machine_host::Error::Install(
                    sheprd_machine_host::install::Error::AnotherInstall,
                ) => ErrorCode::Busy,
                _ => ErrorCode::Internal,
            },
            Self::InvalidRequest(_) => ErrorCode::InvalidRequest,
            Self::History(_)
            | Self::Internal(_)
            | Self::Io(_)
            | Self::Randomness(_)
            | Self::SocketInUse { .. } => ErrorCode::Internal,
            Self::LeaseExpired => ErrorCode::LeaseExpired,
            Self::MachineNotRunning(_) => ErrorCode::MachineNotRunning,
            Self::MachineRunning(_) => ErrorCode::MachineRunning,
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::Paused(_) | Self::PausedOnRequest => ErrorCode::Paused,
            Self::Preempted(_) => ErrorCode::Preempted,
            Self::Unauthorized(_) => ErrorCode::Unauthorized,
            Self::Unsupported(_) => ErrorCode::Unsupported,
        };
        (code, self.to_string())
    }

    /// [`Self::to_wire`] for a client that may not know [`ErrorCode::Paused`]:
    /// it gets the refusal an older broker would have sent.
    pub fn to_wire_for(&self, knows_paused: bool) -> (ErrorCode, String) {
        let (code, message) = self.to_wire();
        let code = match self {
            Self::Paused(_) if !knows_paused => ErrorCode::Preempted,
            Self::PausedOnRequest if !knows_paused => ErrorCode::Unauthorized,
            _ => code,
        };
        (code, message)
    }
}
