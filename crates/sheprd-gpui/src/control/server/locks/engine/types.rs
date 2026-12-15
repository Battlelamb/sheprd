//! Core data structures for the lock table and Wait-For Graph.

use super::super::path::NormalizedPath;
use crate::control::protocol::{
    Caller,
    locks::{DEFAULT_TTL_SECONDS, LockConflict, LockEntry, LockOwnerInfo, LockProvenance},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Identity of a pane or terminal owning/waiting on locks.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct OwnerKey {
    pub daemon: Option<String>,
    pub pane: Option<String>,
    pub terminal: Option<String>,
}

impl OwnerKey {
    /// Extracts the owner identity from a control socket caller, matching
    /// `machine_claims::owner` (requires a Herdr pane or herdr-core terminal).
    pub(crate) fn from_caller(caller: &Caller) -> Option<Self> {
        if caller.pane_id.is_none() && caller.terminal_id.is_none() {
            return None;
        }
        Some(Self {
            daemon: caller.daemon_socket.clone(),
            pane: caller.pane_id.clone(),
            terminal: caller.terminal_id.clone(),
        })
    }

    pub(crate) fn to_info(&self, meta: &OwnerMeta) -> LockOwnerInfo {
        LockOwnerInfo {
            pane_id: self.pane.clone(),
            terminal_id: self.terminal.clone(),
            label: meta.label.clone(),
            agent_status: meta.agent_status.clone(),
            blocked: meta.blocked,
        }
    }
}

/// Live UI/agent metadata associated with a lock owner.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnerMeta {
    pub label: Option<String>,
    pub agent_status: Option<String>,
    pub blocked: bool,
}

#[derive(Clone, Debug)]
pub(in crate::control::server::locks) struct LockRecord {
    pub(in crate::control::server::locks) endpoint: String,
    pub(in crate::control::server::locks) path: NormalizedPath,
    pub(in crate::control::server::locks) owner: OwnerKey,
    pub(in crate::control::server::locks) owner_meta: OwnerMeta,
    pub(in crate::control::server::locks) provenance: LockProvenance,
    pub(in crate::control::server::locks) reason: Option<String>,
    pub(in crate::control::server::locks) expires_at: Instant,
}

impl LockRecord {
    pub(in crate::control::server::locks) fn to_entry(&self, now: Instant) -> LockEntry {
        LockEntry {
            endpoint: self.endpoint.clone(),
            path: self.path.as_str().to_owned(),
            owner: self.owner.to_info(&self.owner_meta),
            provenance: self.provenance,
            reason: self.reason.clone(),
            remaining_seconds: self.expires_at.saturating_duration_since(now).as_secs(),
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::control::server::locks) struct WaitEntry {
    pub(in crate::control::server::locks) id: u64,
    pub(in crate::control::server::locks) sequence: u64,
    pub(in crate::control::server::locks) endpoint: String,
    pub(in crate::control::server::locks) owner: OwnerKey,
    pub(in crate::control::server::locks) owner_meta: OwnerMeta,
    pub(in crate::control::server::locks) paths: Vec<NormalizedPath>,
    pub(in crate::control::server::locks) blocked_by: Vec<OwnerKey>,
    pub(in crate::control::server::locks) since: Instant,
    pub(in crate::control::server::locks) alive: Arc<AtomicBool>,
}

/// RAII guard held by a parked `Watch`; dropping it immediately marks the
/// waiter inactive so the Wait-For Graph never retains stale edges.
pub(crate) struct WaiterGuard {
    pub(super) alive: Arc<AtomicBool>,
}

impl Drop for WaiterGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

/// Event emitted for `events.rs` (`EventKind::Lock`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LockEvent {
    pub subject: String,
    pub detail: String,
}

/// Inputs for a single atomic claim attempt.
pub(crate) struct ClaimRequest {
    pub endpoint: String,
    pub owner: OwnerKey,
    pub owner_meta: OwnerMeta,
    pub paths: Vec<NormalizedPath>,
    pub provenance: LockProvenance,
    pub reason: Option<String>,
    pub ttl: Duration,
    /// Present when this attempt is a parked waiter checking whether it can now proceed.
    pub waiter_sequence: Option<u64>,
}

impl ClaimRequest {
    pub(crate) fn default_ttl() -> Duration {
        Duration::from_secs(DEFAULT_TTL_SECONDS)
    }
}

/// Result of a single atomic claim attempt.
#[derive(Debug)]
pub(crate) enum ClaimOutcome {
    Granted(Vec<LockEntry>),
    CapacityFull,
    Conflict {
        conflicts: Vec<LockConflict>,
        /// Earlier FIFO waiters blocking this requester (for starvation prevention).
        queued_behind: Vec<LockOwnerInfo>,
        any_holder_blocked: bool,
    },
}

/// Describes one cycle detected in the Wait-For Graph.
#[derive(Clone, Debug)]
pub(crate) struct DeadlockReport {
    pub requester: LockOwnerInfo,
    pub requester_holds: Vec<String>,
    pub requester_wants: Vec<String>,
    pub cycle: Vec<(LockOwnerInfo, Vec<String>)>,
}

impl DeadlockReport {
    pub(crate) fn format_message(&self) -> String {
        let chain = self
            .cycle
            .iter()
            .map(|(owner, wants)| format!("{} (wants {})", owner.display_name(), wants.join(", ")))
            .collect::<Vec<_>>()
            .join(" -> ");
        let holds = if self.requester_holds.is_empty() {
            "none".to_owned()
        } else {
            self.requester_holds.join(", ")
        };
        format!(
            "Deadlock detected: {} holds [{}] and requested [{}]; cycle: {chain} -> {}",
            self.requester.display_name(),
            holds,
            self.requester_wants.join(", "),
            self.requester.display_name(),
        )
    }
}

/// Error returned when releasing locks.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReleaseError {
    OwnedByOther(String),
}
