//! Path-scoped advisory file locks across tabs sharing a checkout: atomic
//! multi-path claims, exact Wait-For Graph deadlock reporting, turn-scoped hook
//! leases, and explicit force-unlock requests.
use serde::{Deserialize, Serialize};

/// Maximum number of paths in a single lock request.
pub const MAX_PATHS: usize = 64;
/// Maximum number of simultaneously active locks kept by the server.
pub const MAX_ACTIVE_LOCKS: usize = 256;
/// Maximum UTF-8 byte length of a lock reason string.
pub const MAX_REASON: usize = 120;
/// Maximum UTF-8 byte length of a single path string.
pub const MAX_PATH_LEN: usize = 4096;
/// Default idle lease TTL in seconds (15 minutes).
pub const DEFAULT_TTL_SECONDS: u64 = 15 * 60;

/// How a lock was acquired: explicit CLI leases survive across turns, while
/// hook-acquired leases auto-release when the agent's turn finishes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockProvenance {
    #[default]
    Manual,
    Hook,
}

impl LockProvenance {
    pub fn name(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Hook => "hook",
        }
    }
}

fn is_manual(provenance: &LockProvenance) -> bool {
    *provenance == LockProvenance::Manual
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LockOp {
    /// Atomically claim one or more paths (files or directories).
    Claim {
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "is_zero")]
        wait_seconds: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "is_manual")]
        provenance: LockProvenance,
    },
    /// Release the caller's own locks: specific paths, or all held by this pane.
    Release {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        all: bool,
        /// Release only `Hook`-provenance locks (used at turn end).
        #[serde(default, skip_serializing_if = "is_false")]
        hook_only: bool,
    },
    /// List active locks and waiters in the caller's checkout, or all checkouts.
    List {
        #[serde(default, skip_serializing_if = "is_false")]
        all: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root: Option<String>,
        /// Also return recently released locks in the same scope for attribution.
        #[serde(default, skip_serializing_if = "is_false")]
        include_recent: bool,
    },
    /// Non-mutating conflict check for one or more paths.
    Check { paths: Vec<String> },
    /// Force-unlock paths held by another pane (opens user confirmation in app).
    Unlock {
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        force: bool,
    },
}

impl LockOp {
    pub fn wait_seconds(&self) -> u64 {
        match self {
            Self::Claim { wait_seconds, .. } => *wait_seconds,
            Self::Release { .. } | Self::List { .. } | Self::Check { .. } | Self::Unlock { .. } => {
                0
            }
        }
    }

    /// Validates protocol bounds before the server touches the filesystem.
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Claim {
                paths,
                reason,
                wait_seconds,
                ..
            } => {
                validate_non_empty_paths(paths)?;
                if *wait_seconds > super::MAX_WAIT_SECONDS {
                    return Err("wait_seconds exceeds the maximum wait bound");
                }
                if let Some(reason) = reason {
                    if reason.len() > MAX_REASON {
                        return Err("Lock reason is too long");
                    }
                    if reason.chars().any(char::is_control) {
                        return Err("Lock reason must not contain control characters");
                    }
                }
                Ok(())
            }
            Self::Release { paths, all, .. } => {
                if !*all && paths.is_empty() {
                    return Err("Specify at least one path or --all to release");
                }
                if !paths.is_empty() {
                    validate_non_empty_paths(paths)?;
                }
                Ok(())
            }
            Self::List { root, .. } => {
                if let Some(root) = root {
                    validate_path(root)?;
                }
                Ok(())
            }
            Self::Check { paths } => validate_non_empty_paths(paths),
            Self::Unlock { paths, force } => {
                if !*force {
                    return Err("Breaking another pane's lock requires --force");
                }
                validate_non_empty_paths(paths)
            }
        }
    }
}

fn validate_non_empty_paths(paths: &[String]) -> Result<(), &'static str> {
    if paths.is_empty() {
        return Err("Specify at least one path");
    }
    if paths.len() > MAX_PATHS {
        return Err("Too many paths in one lock request");
    }
    for path in paths {
        validate_path(path)?;
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("Lock path must not be empty");
    }
    if path.len() > MAX_PATH_LEN {
        return Err("Lock path is too long");
    }
    if path.chars().any(char::is_control) {
        return Err("Lock path must not contain control characters");
    }
    Ok(())
}

/// Human- and machine-readable identity of a pane/terminal holding or waiting on a lock.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockOwnerInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_status: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub blocked: bool,
}

impl LockOwnerInfo {
    /// Short human-readable owner tag for conflict messages and listings.
    pub fn display_name(&self) -> String {
        let id = self
            .pane_id
            .as_deref()
            .or(self.terminal_id.as_deref())
            .unwrap_or("unknown");
        match self.label.as_deref().filter(|label| !label.is_empty()) {
            Some(label) => format!("{label} ({id})"),
            None => id.to_owned(),
        }
    }
}

/// One active file or folder lock.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockEntry {
    pub endpoint: String,
    pub path: String,
    pub owner: LockOwnerInfo,
    pub provenance: LockProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub remaining_seconds: u64,
}

/// One pane currently parked waiting to claim locks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockWaiterInfo {
    pub endpoint: String,
    pub owner: LockOwnerInfo,
    pub paths: Vec<String>,
    pub waiting_seconds: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<LockOwnerInfo>,
}

/// A conflicting lock held by another owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockConflict {
    pub requested_path: String,
    pub held_path: String,
    pub holder: LockOwnerInfo,
    pub provenance: LockProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub remaining_seconds: u64,
}

/// Why a previously held file lock ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockReleaseKind {
    Released,
    TurnEnded,
    Expired,
    ForceUnlocked,
    PaneClosed,
}

impl LockReleaseKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Released => "released",
            Self::TurnEnded => "turn_ended",
            Self::Expired => "expired",
            Self::ForceUnlocked => "force_unlocked",
            Self::PaneClosed => "pane_closed",
        }
    }
}

/// One recently released lock, kept briefly so sibling agents can see who
/// edited a file after its turn-scoped or manual lease ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentLockEntry {
    pub endpoint: String,
    pub path: String,
    pub owner: LockOwnerInfo,
    pub provenance: LockProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub outcome: LockReleaseKind,
    pub released_seconds_ago: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Claimed {
        locks: Vec<LockEntry>,
        #[serde(default, skip_serializing_if = "is_false")]
        waited: bool,
    },
    Released {
        paths: Vec<String>,
    },
    Listed {
        locks: Vec<LockEntry>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        waiters: Vec<LockWaiterInfo>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent: Vec<RecentLockEntry>,
    },
    Checked {
        available: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        conflicts: Vec<LockConflict>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent: Vec<RecentLockEntry>,
    },
    Unlocked {
        paths: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        pending_confirmation: bool,
        message: String,
    },
}

#[cfg(test)]
mod tests;
