//! Stream 0 control RPC and sequenced state event protocol for
//! `sheprd-acp daemon`.
//!
//! Uses length-prefixed JSON framing bounded to [`MAX_FRAME_SIZE`] (16 MiB),
//! delegating frame encoding and decoding directly to `sheprd_chat_protocol`.

use std::{
    collections::BTreeMap,
    fmt,
    io::{Read, Write},
    str::FromStr,
};

use serde::{Deserialize, Serialize};
pub use sheprd_backend::{Process, ResumeCommand, TerminalId};
pub use sheprd_chat_protocol::{Agent, ClientKind, CommandId, EndpointId, thread::ThreadId};
pub use sheprd_session::spaces::{Edit, Spaces, Workspace};

use crate::{Error, Result, boot::BootId};

/// Stream 0 protocol version; clients and daemon must agree exactly.
pub const VERSION: u32 = 1;

/// Additive protocol revision within [`VERSION`].
pub const REVISION: u32 = 1;

/// Multiplexer protocol version that reserves stream 0 for this protocol and
/// prefixes new stream opens with [`StreamKind`].
pub const MULTIPLEX_V3: u32 = 3;

/// Maximum wire frame payload size (16 MiB), matching `sheprd-chat-protocol`.
pub const MAX_FRAME_SIZE: usize = sheprd_chat_protocol::MAX_FRAME_SIZE;

/// 1-byte stream target tag prefixed on `multiplex` v3 stream opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum StreamKind {
    /// A chat worker endpoint (`EndpointId`).
    Chat = 0x01,
    /// A detached PTY holder stream (`TerminalId`).
    Terminal = 0x02,
}

impl StreamKind {
    pub const fn tag(self) -> u8 {
        self as u8
    }

    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0x01 => Some(Self::Chat),
            0x02 => Some(Self::Terminal),
            _ => None,
        }
    }
}

impl TryFrom<u8> for StreamKind {
    type Error = Error;

    fn try_from(tag: u8) -> Result<Self> {
        Self::from_tag(tag).ok_or(Error::InvalidFrameTag(tag))
    }
}

/// Execution lifecycle state for terminals and chats persisted by the daemon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Idle,
    Running,
    Working,
    Blocked,
    Resuming,
    Exited,
    Crashed,
    Lost,
}

impl RunState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Resuming => "resuming",
            Self::Exited => "exited",
            Self::Crashed => "crashed",
            Self::Lost => "lost",
        }
    }
}

impl fmt::Display for RunState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for RunState {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "idle" => Ok(Self::Idle),
            "running" => Ok(Self::Running),
            "working" => Ok(Self::Working),
            "blocked" => Ok(Self::Blocked),
            "resuming" => Ok(Self::Resuming),
            "exited" => Ok(Self::Exited),
            "crashed" => Ok(Self::Crashed),
            "lost" => Ok(Self::Lost),
            other => Err(Error::InvalidState {
                field: "run_state",
                value: other.to_owned(),
            }),
        }
    }
}

/// How a terminal should be restored after an OS reboot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BootPolicy {
    /// Open the user's shell in the saved working directory with restored scrollback.
    #[default]
    Shell,
    /// Automatically relaunch the recorded `argv` in the saved working directory.
    AutoRestart,
    /// Open a shell in the saved working directory with a banner naming the previous command.
    Confirm,
}

impl BootPolicy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::AutoRestart => "auto_restart",
            Self::Confirm => "confirm",
        }
    }
}

impl fmt::Display for BootPolicy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for BootPolicy {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "shell" => Ok(Self::Shell),
            "auto_restart" => Ok(Self::AutoRestart),
            "confirm" => Ok(Self::Confirm),
            other => Err(Error::InvalidState {
                field: "boot_policy",
                value: other.to_owned(),
            }),
        }
    }
}

/// Classification of the daemon's previous shutdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShutdownKind {
    /// Clean `SIGTERM`/`SIGINT` or OS-initiated graceful shutdown.
    Graceful,
    /// Planned hot-upgrade drain (`Op::DrainAndReload`) with holders preserved.
    Upgrade,
    /// Crash, `SIGKILL`, or unexpected host power loss.
    Unexpected,
}

impl ShutdownKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Graceful => "graceful",
            Self::Upgrade => "upgrade",
            Self::Unexpected => "unexpected",
        }
    }
}

impl fmt::Display for ShutdownKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for ShutdownKind {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "graceful" => Ok(Self::Graceful),
            "upgrade" => Ok(Self::Upgrade),
            "unexpected" => Ok(Self::Unexpected),
            other => Err(Error::InvalidState {
                field: "last_shutdown_kind",
                value: other.to_owned(),
            }),
        }
    }
}

/// Client handshake sent as the first message on Stream 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub client: ClientKind,
    pub version: u32,
    #[serde(default)]
    pub revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
}

/// Server handshake answering [`Hello`] on Stream 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub version: u32,
    pub revision: u32,
    pub boot_id: BootId,
    pub daemon_version: String,
    pub seq: u64,
}

/// Client-to-daemon Stream 0 frame envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
#[allow(clippy::large_enum_variant)]
pub enum ClientFrame {
    Hello(Hello),
    Request(Request),
}

/// Daemon-to-client Stream 0 frame envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ServerFrame {
    Welcome(Welcome),
    Reply(Reply),
    Event(Event),
}

/// An idempotent RPC request identified by [`CommandId`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: CommandId,
    pub op: Op,
}

/// Stream 0 control operations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum Op {
    Ping,
    Info,
    ListState,
    EditSpaces {
        edits: Vec<Edit>,
    },
    SpawnTerminal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<String>,
        cwd: String,
        #[serde(default)]
        argv: Vec<String>,
        #[serde(default)]
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
        #[serde(default)]
        boot_policy: BootPolicy,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        labels: BTreeMap<String, String>,
    },
    KillTerminal {
        id: TerminalId,
    },
    ResizeTerminal {
        id: TerminalId,
        cols: u16,
        rows: u16,
    },
    UpdateTerminalMeta {
        id: TerminalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boot_policy: Option<BootPolicy>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_double_option"
        )]
        label: Option<Option<String>>,
    },
    CreateChat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<String>,
        cwd: String,
        agent: Agent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default)]
        auto_accept: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continue_from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        find_file: Option<String>,
    },
    WakeChat {
        thread_id: ThreadId,
    },
    RenameChat {
        thread_id: ThreadId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    ArchiveChat {
        thread_id: ThreadId,
    },
    DeleteChat {
        thread_id: ThreadId,
    },
    SetChatAutoContinue {
        thread_id: ThreadId,
        enabled: bool,
    },
    CaptureTerminal {
        id: TerminalId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_bytes: Option<usize>,
    },
    SendTerminalInput {
        id: TerminalId,
        bytes: Vec<u8>,
    },
    DrainAndReload,
}

/// Reply to one [`Request`], carrying the daemon's monotonic sequence number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub id: CommandId,
    pub seq: u64,
    pub result: std::result::Result<ReplyBody, RpcError>,
}

/// Successful payload of a [`Reply`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ReplyBody {
    Ok,
    Pong,
    Info(Box<DaemonInfoSnapshot>),
    State(Box<StateSnapshot>),
    Spaces { version: u64, spaces: Box<Spaces> },
    Terminal(Box<TerminalRecord>),
    Chat(Box<ChatRecord>),
    Capture { bytes: Vec<u8> },
}

/// Summary returned by [`Op::Info`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonInfoSnapshot {
    pub boot_id: BootId,
    pub chat_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_shutdown_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_shutdown_kind: Option<ShutdownKind>,
    pub pid: u32,
    pub protocol_revision: u32,
    pub protocol_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revival: Option<RevivalStatus>,
    pub terminal_count: usize,
    pub uptime_ms: u64,
    pub version: String,
}

/// Progress snapshot of post-reboot eager revival.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevivalStatus {
    pub total: u32,
    pub completed: u32,
    pub failed: u32,
}

/// Machine-readable error code inside [`RpcError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RpcErrorCode {
    InvalidRequest,
    NotFound,
    AlreadyExists,
    Conflict,
    SpacesRejected,
    Unavailable,
    Internal,
    Unsupported,
    #[serde(other)]
    Other,
}

/// Structured error returned in [`Reply::result`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: RpcErrorCode,
    pub message: String,
}

impl RpcError {
    pub fn new(code: RpcErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Sequenced state change emitted on Stream 0 with no gaps after [`Op::ListState`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub kind: EventKind,
}

/// Event payload variants emitted on Stream 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum EventKind {
    SpacesUpdated {
        version: u64,
        spaces: Box<Spaces>,
    },
    TerminalUpserted(Box<TerminalRecord>),
    TerminalRemoved {
        id: TerminalId,
    },
    ChatUpserted(Box<ChatRecord>),
    ChatRemoved {
        thread_id: ThreadId,
    },
    RevivalProgress {
        total: u32,
        completed: u32,
        failed: u32,
    },
}

/// Complete daemon state snapshot at sequence `seq`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub seq: u64,
    pub boot_id: BootId,
    pub spaces_version: u64,
    pub spaces: Spaces,
    pub terminals: Vec<TerminalRecord>,
    pub chats: Vec<ChatRecord>,
}

/// Durable metadata for one daemon-managed terminal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRecord {
    pub id: TerminalId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub cwd: String,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<Process>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc7577: Option<ResumeCommand>,
    #[serde(default)]
    pub boot_policy: BootPolicy,
    pub run_state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_boot_id: Option<BootId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub updated_at: i64,
    #[serde(default)]
    pub closed: bool,
}

fn default_true() -> bool {
    true
}

/// Preserves explicit JSON `null` as `Some(None)` while omitted fields stay `None`.
fn deserialize_double_option<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

/// Durable metadata for one daemon-managed agent chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRecord {
    pub thread_id: ThreadId,
    pub endpoint_id: EndpointId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    pub cwd: String,
    pub agent: Agent,
    pub adapter: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub run_state: RunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool: Option<String>,
    #[serde(default = "default_true")]
    pub auto_continue: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_resume_turn_id: Option<String>,
    #[serde(default)]
    pub auto_resume_count: u32,
    #[serde(default)]
    pub queued_prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_boot_id: Option<BootId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pid: Option<u32>,
    #[serde(default)]
    pub archived: bool,
    pub updated_at: i64,
}

/// Encodes `message` as a 4-byte LE length-prefixed JSON frame.
pub fn encode_frame<M: Serialize>(message: &M) -> Result<Vec<u8>> {
    Ok(sheprd_chat_protocol::encode_frame(message)?)
}

/// Encodes `message` into `scratch`, reusing its allocation.
pub fn encode_frame_into<M: Serialize>(message: &M, scratch: &mut Vec<u8>) -> Result<()> {
    Ok(sheprd_chat_protocol::encode_frame_into(message, scratch)?)
}

/// Writes one length-prefixed JSON frame and flushes `writer`.
pub fn write_frame<W: Write, M: Serialize>(writer: &mut W, message: &M) -> Result<()> {
    Ok(sheprd_chat_protocol::write_frame(writer, message)?)
}

/// Writes one length-prefixed JSON frame into `writer` without flushing.
pub fn write_frame_buffered<W: Write, M: Serialize>(
    writer: &mut W,
    message: &M,
    scratch: &mut Vec<u8>,
) -> Result<()> {
    Ok(sheprd_chat_protocol::write_frame_buffered(
        writer, message, scratch,
    )?)
}

/// Reads one length-prefixed JSON frame, or `Ok(None)` on clean EOF between frames.
pub fn read_frame<R: Read, M: serde::de::DeserializeOwned>(reader: &mut R) -> Result<Option<M>> {
    Ok(sheprd_chat_protocol::read_frame(reader)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
