//! Wire protocol between `sheprd-machine-broker` and its clients.
//!
//! Each frame is a 4-byte big-endian length followed by a UTF-8 JSON body.
//! Request frames are capped at [`MAX_REQUEST_BYTES`] and response frames at
//! [`MAX_RESPONSE_BYTES`] before any payload buffer is allocated.

mod context;
mod history;
mod install;
mod settings;

pub use context::OwnerContext;
pub use history::{History, MAX_HISTORY_LIMIT, Turn, TurnEnd};
pub use install::{DEFAULT_LINUX_IMAGE, InstallInfo, InstallPhase, MACOS_INSTALL};
pub use settings::{
    AgentRules, BrokerSettings, MIN_AGENT_LEASE_SECONDS, NewMachineDefaults, OnQuit, SettingsChange,
};

use crate::{Error, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fmt,
    io::{Read, Write},
};

/// Current wire protocol version.
pub const PROTOCOL_VERSION: u32 = 1;
/// Largest request frame accepted by the broker (256 KiB).
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
/// Largest response frame accepted by a client (matches guest screenshots).
pub const MAX_RESPONSE_BYTES: usize = sheprd_machine_protocol::MAX_REPLY;

/// Default lease lifetime when a caller does not specify one.
pub const DEFAULT_LEASE_TTL_SECONDS: u64 = 60;
/// Shortest lease lifetime accepted by the broker.
pub const MIN_LEASE_TTL_SECONDS: u64 = 5;
/// Longest lease lifetime accepted by the broker (1 hour).
pub const MAX_LEASE_TTL_SECONDS: u64 = 3600;
/// Longest time a `claim` call may wait in the queue.
pub const MAX_WAIT_SECONDS: u64 = 600;
/// Longest duration allowed for a guest `Exec` command (10 minutes).
pub const MAX_EXEC_TIMEOUT_MS: u64 = 600_000;

/// Maximum length of an owner identifier, display label, project, or worktree.
pub const MAX_OWNER_BYTES: usize = 128;
/// Maximum length of a `pause_for_human` reason.
pub const MAX_REASON_BYTES: usize = 512;
/// Maximum number of audit entries returned in one response.
pub const MAX_AUDIT_LIMIT: u32 = 500;
/// Maximum number of domains in a network allowlist policy.
pub const MAX_ALLOWLIST_DOMAINS: usize = 128;

/// Opaque broker-issued capability token identifying one active lease.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LeaseId(String);

impl LeaseId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LeaseId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Priority class of a broker client.
///
/// Humans take precedence over agents and automations in the wait queue, and
/// only a human may preempt an active driver via [`Request::TakeOver`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    Human,
    Agent,
    Automation,
}

impl OwnerKind {
    /// Numeric priority for queue ordering (higher wins).
    pub const fn priority(self) -> u8 {
        match self {
            Self::Human => 3,
            Self::Agent => 2,
            Self::Automation => 1,
        }
    }
}

/// Identifies the client holding or requesting a lease.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Owner {
    /// Stable client/session identifier (for example `sheprd-ui`, `moltis-7f2a`).
    pub id: String,
    /// Human-readable label shown in the menu bar, Sheprd UI, and audit log.
    pub label: String,
    pub kind: OwnerKind,
    /// Where the client says it works, when it says so. Boxed, as owners travel
    /// inside every request and lease.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<OwnerContext>>,
}

impl Owner {
    /// Constructs and validates an [`Owner`].
    pub fn new(id: impl Into<String>, label: impl Into<String>, kind: OwnerKind) -> Result<Self> {
        let owner = Self {
            id: id.into(),
            label: label.into(),
            kind,
            context: None,
        };
        owner.validate()?;
        Ok(owner)
    }

    /// The same client, working in `context`.
    #[must_use]
    pub fn with_context(mut self, context: Option<OwnerContext>) -> Self {
        self.context = context.map(Box::new);
        self
    }

    /// Name for people: `Claude Code (forecast / week-view)`, or the label alone.
    pub fn display_name(&self) -> String {
        match &self.context {
            Some(context) => format!("{} ({})", self.label, context.label()),
            None => self.label.clone(),
        }
    }

    /// Checks length and printable-character invariants.
    pub fn validate(&self) -> Result<()> {
        validate_printable("owner id", &self.id)?;
        validate_printable("owner label", &self.label)?;
        self.context
            .as_ref()
            .map_or(Ok(()), |context| context.validate())
    }
}

fn validate_printable(field: &'static str, value: &str) -> Result<()> {
    let [empty, long, control] = match field {
        "owner id" => [
            "id must not be empty",
            "id exceeds 128 bytes",
            "id must not contain control characters",
        ],
        "project" => [
            "project must not be empty",
            "project exceeds 128 bytes",
            "project must not contain control characters",
        ],
        "worktree" => [
            "worktree must not be empty",
            "worktree exceeds 128 bytes",
            "worktree must not contain control characters",
        ],
        _ => [
            "label must not be empty",
            "label exceeds 128 bytes",
            "label must not contain control characters",
        ],
    };
    if value.trim().is_empty() {
        return Err(Error::InvalidOwner(empty));
    }
    if value.len() > MAX_OWNER_BYTES {
        return Err(Error::InvalidOwner(long));
    }
    if value.chars().any(char::is_control) {
        return Err(Error::InvalidOwner(control));
    }
    Ok(())
}

/// Whether a lease has exclusive write/drive control or read-only observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseRole {
    Driver,
    Watcher,
}

/// Requested guest network isolation policy for a claimed machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NetworkPolicy {
    /// Guest reaches the internet without reaching host loopback or LAN.
    Isolated,
    /// Standard host NAT networking.
    #[default]
    HostNat,
    /// Filtered outbound access restricted to the listed domains.
    Allowlist { domains: Vec<String> },
}

/// Parameters controlling how a [`Request::Claim`] lease behaves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeasePolicy {
    /// Requested lease duration in seconds; renewed on heartbeat or use.
    #[serde(default = "default_ttl_seconds")]
    pub ttl_seconds: u64,
    /// Maximum seconds to wait if the machine or host capacity is busy.
    #[serde(default)]
    pub wait_seconds: u64,
    /// When claiming an image, delete the cloned machine automatically when
    /// the lease ends or expires.
    #[serde(default)]
    pub disposable: bool,
    /// Network isolation policy requested for the lease.
    #[serde(default)]
    pub network: NetworkPolicy,
}

const fn default_ttl_seconds() -> u64 {
    DEFAULT_LEASE_TTL_SECONDS
}

impl Default for LeasePolicy {
    fn default() -> Self {
        Self {
            ttl_seconds: DEFAULT_LEASE_TTL_SECONDS,
            wait_seconds: 0,
            disposable: false,
            network: NetworkPolicy::HostNat,
        }
    }
}

impl LeasePolicy {
    /// Policy for claiming a fresh disposable clone of an image.
    pub fn disposable(ttl_seconds: u64) -> Self {
        Self {
            ttl_seconds,
            wait_seconds: 0,
            disposable: true,
            network: NetworkPolicy::HostNat,
        }
    }

    /// Clamps `ttl_seconds` and `wait_seconds` into broker bounds.
    pub fn clamped_ttl(&self) -> u64 {
        clamp_ttl(self.ttl_seconds)
    }

    pub fn clamped_wait(&self) -> u64 {
        self.wait_seconds.min(MAX_WAIT_SECONDS)
    }
}

/// Clamps an optional TTL into `[MIN_LEASE_TTL_SECONDS, MAX_LEASE_TTL_SECONDS]`.
pub fn clamp_ttl(ttl_seconds: u64) -> u64 {
    ttl_seconds.clamp(MIN_LEASE_TTL_SECONDS, MAX_LEASE_TTL_SECONDS)
}

/// What a caller wants to claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClaimTarget {
    /// Claim an existing named machine on disk.
    Machine { name: String },
    /// Clone a golden image into a fresh machine and claim it.
    Image {
        image: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name_prefix: Option<String>,
    },
}

/// Guest operating system family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestOs {
    Custom,
    Linux,
    Macos,
    Windows,
}

/// Current lifecycle state of a virtual machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MachineState {
    Stopped,
    Starting,
    Running,
    Saving,
    Failed { message: String },
}

impl MachineState {
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Saving)
    }
}

/// Public summary of a machine's active driver lease (never exposes `LeaseId`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseSummary {
    pub owner: Owner,
    pub role: LeaseRole,
    pub disposable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_image: Option<String>,
    pub expires_in_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_for_human: Option<String>,
}

/// Full details returned to the holder of a newly created or renewed lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseInfo {
    pub lease_id: LeaseId,
    pub machine: String,
    pub owner: Owner,
    pub role: LeaseRole,
    pub disposable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_image: Option<String>,
    pub expires_in_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_for_human: Option<String>,
}

/// Summary of a machine known to the broker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    pub name: String,
    pub guest_os: GuestOs,
    pub state: MachineState,
    pub saved: bool,
    pub ready: bool,
    pub disk_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<LeaseSummary>,
    pub watchers: u32,
    pub disposable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_image: Option<String>,
    /// The agent waiting for a person to hand the machine back. Boxed, as
    /// machines travel inside replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked: Option<Box<LeaseSummary>>,
}

/// Summary of a golden image stored on this host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub name: String,
    pub guest_os: GuestOs,
    pub disk_bytes: u64,
}

/// VM slot accounting for this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapacityInfo {
    /// Running VMs managed by this broker / Sheprd.
    pub in_use: u32,
    /// Running VMs owned by other processes (such as Tart or standalone QEMU).
    pub other_vms: u32,
    /// Maximum simultaneous VMs allowed on this host (2 on macOS).
    pub limit: u32,
    /// Remaining free VM slots.
    pub available: u32,
}

impl CapacityInfo {
    pub fn new(in_use: u32, other_vms: u32, limit: u32) -> Self {
        let total = in_use.saturating_add(other_vms);
        Self {
            in_use,
            other_vms,
            limit,
            available: limit.saturating_sub(total),
        }
    }
}

/// One record in the broker's bounded audit log. Never contains secrets,
/// typed text, or command output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub seq: u64,
    pub timestamp_ms: u64,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
    pub outcome: String,
}

/// Typed refusal code returned by the broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    // keep-sorted start
    AgentRefused,
    AgentUnreachable,
    AlreadyExists,
    Busy,
    CapacityFull,
    Internal,
    InvalidRequest,
    LeaseExpired,
    MachineNotRunning,
    MachineRunning,
    NotFound,
    /// A person is using the machine; the lease still stands and works again
    /// once they hand it back. Sent only to clients whose `hello` says they
    /// know it, as older ones cannot read it.
    Paused,
    Preempted,
    Unauthorized,
    Unsupported,
    // keep-sorted end
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            // keep-sorted start
            Self::AgentRefused => "agent_refused",
            Self::AgentUnreachable => "agent_unreachable",
            Self::AlreadyExists => "already_exists",
            Self::Busy => "busy",
            Self::CapacityFull => "capacity_full",
            Self::Internal => "internal",
            Self::InvalidRequest => "invalid_request",
            Self::LeaseExpired => "lease_expired",
            Self::MachineNotRunning => "machine_not_running",
            Self::MachineRunning => "machine_running",
            Self::NotFound => "not_found",
            Self::Paused => "paused",
            Self::Preempted => "preempted",
            Self::Unauthorized => "unauthorized",
            Self::Unsupported => "unsupported",
            // keep-sorted end
        };
        formatter.write_str(text)
    }
}

/// Requests accepted by `sheprd-machine-broker`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Handshake and broker identity.
    Hello {
        client: Owner,
        /// Whether this client can read [`ErrorCode::Paused`].
        #[serde(default, skip_serializing_if = "is_false")]
        knows_paused: bool,
    },
    /// Combined snapshot of machines, images, and capacity.
    Status,
    /// Installed machines and their current leases.
    ListMachines,
    /// Golden images available for cloning.
    ListImages,
    /// Current VM slot usage and availability.
    Capacity,
    /// Acquire an exclusive driver lease on a machine or a fresh image clone.
    Claim {
        target: ClaimTarget,
        owner: Owner,
        #[serde(default)]
        policy: LeasePolicy,
    },
    /// Heartbeat / extend an active driver or watcher lease.
    Renew {
        lease_id: LeaseId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
    },
    /// Whether a lease may act on its machine right now. Unlike a renewal it
    /// changes nothing and leaves no trace, so it can precede every key. An
    /// older broker refuses it as an invalid request.
    CheckLease { lease_id: LeaseId },
    /// Release an active lease (and delete its clone if disposable).
    Release { lease_id: LeaseId },
    /// Immediately preempt the current driver (human callers only).
    ///
    /// When `keep_machine` is `true`, a disposable clone is promoted to a
    /// persistent machine so lease expiry or release will not delete its disk
    /// or saved state.
    ///
    /// When `keep_driver` is `true`, an agent's lease is parked rather than
    /// ended: the agent waits, and gets the machine back when the caller's
    /// lease ends in any way. Otherwise its lease, and any parked one, ends.
    TakeOver {
        machine: String,
        owner: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
        #[serde(default, skip_serializing_if = "is_false")]
        keep_machine: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        keep_driver: bool,
    },
    /// End a person's lease and return the machine to the agent waiting for
    /// it. Refused with `not_found`, keeping the lease, when no agent waits.
    HandBack { lease_id: LeaseId },
    /// Mark a lease as waiting on human intervention (e.g. sign-in or 2FA).
    PauseForHuman { lease_id: LeaseId, reason: String },
    /// Transfer a running machine's lease to another owner.
    Handoff {
        lease_id: LeaseId,
        to: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
    },
    /// Acquire a read-only watcher lease on a machine.
    Watch {
        machine: String,
        owner: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
    },
    /// Read or patch next cold boot settings under the driver lease.
    Configure {
        lease_id: LeaseId,
        cpus: Option<u16>,
        memory_gib: Option<u16>,
        display: Option<String>,
    },
    /// Start or resume the leased machine.
    Start { lease_id: LeaseId },
    /// Save the leased machine's memory state and stop it.
    Suspend { lease_id: LeaseId },
    /// Stop the leased machine (graceful shutdown or forced power-off).
    Stop {
        lease_id: LeaseId,
        #[serde(default)]
        force: bool,
    },
    /// Save a stopped leased machine as a golden image.
    Snapshot { lease_id: LeaseId, image: String },
    /// Fork a stopped leased machine into a new named machine and claim it.
    Fork {
        lease_id: LeaseId,
        name: String,
        owner: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
    },
    /// Forward a guest-agent request through the broker's lease enforcement.
    ///
    /// Drivers may send any guest-agent operation; watchers are limited to
    /// read-only operations (`hello`, `screenshot`, `frame`).
    Agent {
        lease_id: LeaseId,
        request: sheprd_machine_protocol::Request,
    },
    /// Immediately preempt all active non-human driver leases and cancel
    /// queued non-human waiters (human callers only).
    EmergencyDisconnect {
        owner: Owner,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Start making a Linux desktop machine from a pinned catalog image
    /// (human callers only). One install runs at a time; progress shows in
    /// [`Reply::Status`] and [`Reply::Install`].
    CreateLinux {
        owner: Owner,
        /// Machine name; the broker picks a free `ubuntu`, `ubuntu-2`, … when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Catalog image id; [`DEFAULT_LINUX_IMAGE`] when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<String>,
    },
    /// Start making a Mac from the newest macOS Apple offers this one (human
    /// callers only). It shares the one install, and its progress, with
    /// [`Self::CreateLinux`].
    CreateMacos {
        owner: Owner,
        /// Machine name; the broker picks a free `mac`, `mac-2`, … when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// Stop the running install, or clear a failed one (human callers only).
    CancelInstall { owner: Owner },
    /// Make machine `name` from an image and drive it (human callers only).
    /// Unlike a claim of an image, it gets exactly that name and needs no free
    /// slot until it starts.
    CreateMachine {
        owner: Owner,
        image: String,
        name: String,
        /// Delete it when its last user leaves.
        #[serde(default, skip_serializing_if = "is_false")]
        disposable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ttl_seconds: Option<u64>,
    },
    /// Delete a machine nobody drives and that is not running, with its disk
    /// (human callers only).
    DeleteMachine { owner: Owner, machine: String },
    /// Rename a machine nobody drives and that is shut down (human callers
    /// only). A suspended one is refused: its saved state knows its old place.
    RenameMachine {
        owner: Owner,
        machine: String,
        name: String,
    },
    /// Make a temporary machine permanent without disturbing who drives it
    /// (human callers only).
    KeepMachine { owner: Owner, machine: String },
    /// Delete an image. Machines made from it stay (human callers only).
    DeleteImage { owner: Owner, image: String },
    /// Rename an image (human callers only).
    RenameImage {
        owner: Owner,
        image: String,
        name: String,
    },
    /// Read what the person decided for every client.
    Settings,
    /// Change one of those settings (human callers only).
    UpdateSettings {
        owner: Owner,
        change: SettingsChange,
    },
    /// Read recent audit log entries.
    Audit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Read who used which machine, from the broker's history on disk.
    History {
        /// Only turns still going at or after this time (Unix milliseconds).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since_ms: Option<u64>,
        /// Only turns begun before this time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until_ms: Option<u64>,
        /// Newest turns, and newest events, to return at most.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Successful broker replies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Hello {
        protocol: u32,
        broker_version: String,
        boot_id: String,
    },
    Status {
        machines: Vec<MachineInfo>,
        images: Vec<ImageInfo>,
        capacity: CapacityInfo,
        /// The machine install under way or the last one that failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        install: Option<InstallInfo>,
    },
    Machines {
        machines: Vec<MachineInfo>,
    },
    Images {
        images: Vec<ImageInfo>,
    },
    Capacity {
        capacity: CapacityInfo,
    },
    Settings {
        cpus: u16,
        memory_gib: u16,
        display: String,
    },
    Claimed {
        lease: LeaseInfo,
    },
    Renewed {
        lease: LeaseInfo,
    },
    /// The lease is good.
    Holds {
        lease: LeaseInfo,
    },
    Released {
        machine: String,
        deleted: bool,
    },
    HandedBack {
        machine: String,
        /// The agent driving again.
        owner: Owner,
    },
    PausedForHuman {
        lease: LeaseInfo,
    },
    Watched {
        lease: LeaseInfo,
    },
    Machine {
        machine: MachineInfo,
    },
    Image {
        image: ImageInfo,
    },
    /// The machine or image a `delete_*` request deleted.
    Deleted {
        name: String,
    },
    /// The person's settings, after the change if one was asked for.
    BrokerSettings {
        settings: BrokerSettings,
        /// Why the saved settings could not be read; the strictest apply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        problem: Option<String>,
    },
    Agent {
        /// Raw JSON reply envelope returned by Sheprd Agent inside the guest.
        payload: serde_json::Value,
    },
    Disconnected {
        preempted: Vec<String>,
    },
    Audit {
        entries: Vec<AuditEntry>,
    },
    History {
        history: History,
    },
    /// The install after a `create_linux`, `create_macos`, or
    /// `cancel_install` request.
    Install {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        install: Option<InstallInfo>,
    },
}

/// Envelope written on the wire for every broker response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WireResponse {
    Ok {
        #[serde(flatten)]
        reply: Reply,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
}

impl WireResponse {
    pub fn ok(reply: Reply) -> Self {
        Self::Ok { reply }
    }

    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            code,
            message: message.into(),
        }
    }

    pub fn into_result(self) -> Result<Reply> {
        match self {
            Self::Ok { reply } => Ok(reply),
            Self::Error { code, message } => Err(Error::Broker { code, message }),
        }
    }
}

/// Writes one length-prefixed JSON frame, rejecting payloads over `max_bytes`.
pub fn write_frame<T: Serialize>(
    mut writer: impl Write,
    value: &T,
    max_bytes: usize,
) -> Result<()> {
    let body = serde_json::to_vec(value)?;
    if body.len() > max_bytes {
        return Err(Error::TooLarge {
            size: body.len(),
            limit: max_bytes,
        });
    }
    let length = u32::try_from(body.len()).map_err(|_| Error::TooLarge {
        size: body.len(),
        limit: max_bytes,
    })?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}

/// Reads one length-prefixed JSON frame, refusing oversized prefixes before
/// allocating the body buffer.
pub fn read_frame<T: DeserializeOwned>(mut reader: impl Read, max_bytes: usize) -> Result<T> {
    let mut prefix = [0u8; 4];
    reader.read_exact(&mut prefix)?;
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > max_bytes {
        return Err(Error::TooLarge {
            size: length,
            limit: max_bytes,
        });
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

#[cfg(test)]
mod tests;
