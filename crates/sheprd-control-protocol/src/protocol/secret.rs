//! Local secret inventory and audit. Only explicitly selected metadata
//! crosses the control socket, never a vault record or a delivery payload.
use serde::{Deserialize, Serialize};
use sheprd_credentials::vault::{CredentialOrigin, Scope, SyncMode, validate_name};
use sheprd_remote_control::control::vault::Target;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretOp {
    List {
        #[serde(default)]
        worktree: bool,
    },
    Vault,
    Open {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Log {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
    },
    Remove {
        name: String,
        #[serde(default)]
        worktree: bool,
    },
}

impl SecretOp {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Open { name: Some(name) } | Self::Remove { name, .. } => {
                validate_name(name).is_ok()
            }
            Self::Log {
                from: Some(from), ..
            } => {
                !from.trim().is_empty() && from.len() <= 256 && !from.chars().any(char::is_control)
            }
            _ => true,
        }
    }

    pub fn wait_seconds(&self) -> u64 {
        match self {
            Self::Open { .. } => 0,
            // Disk reads and the platform metadata key lookup run off-thread.
            _ => 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub name: String,
    pub device: String,
    pub target: Target,
    pub worktree: Option<String>,
    pub dest: String,
    pub generation: u64,
    pub written: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEntry {
    pub name: String,
    pub label: String,
    pub scope: Scope,
    pub sync: SyncMode,
    pub origin: CredentialOrigin,
    pub updated: u64,
    pub delivery_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub time: u64,
    pub action: String,
    pub name: String,
    pub device: String,
    pub target: Target,
    pub dest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    pub result: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    List {
        held: Vec<Held>,
    },
    Vault {
        entries: Vec<VaultEntry>,
        pending_count: usize,
    },
    Log {
        events: Vec<Event>,
    },
    /// Matching copies only. No deletion has taken place.
    ConfirmationRequired {
        copies: Vec<Held>,
    },
}

#[cfg(test)]
mod tests;
