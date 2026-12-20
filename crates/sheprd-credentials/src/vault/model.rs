//! The vault's records, format version 1: JSON in snake_case, the same on
//! every platform. Fields the phones do not write yet (`origin`, `sync`,
//! `deliveries`) default when absent, so a phone's file reads here.

use super::{Error, Result};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

/// The most entries one vault holds.
pub const MAX_ENTRIES: usize = 1_000;
/// The longest label, in characters.
pub const MAX_LABEL: usize = 200;
/// The longest note, in bytes.
pub const MAX_NOTE: usize = 4 * 1024;

/// Who may be offered an entry. Empty means "ask me every time, anywhere".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    #[serde(default)]
    pub any_computer: bool,
    /// Computers by device id, so a renamed computer keeps its allowance.
    #[serde(default)]
    pub computers: Vec<String>,
    /// Normalized remote URLs, on any computer allowed above.
    #[serde(default)]
    pub repositories: Vec<String>,
}

impl Scope {
    /// A scope for one computer alone, as a desktop keeps for itself.
    #[must_use]
    pub fn only(computer: &str) -> Self {
        Self {
            any_computer: false,
            computers: vec![computer.to_owned()],
            repositories: Vec::new(),
        }
    }

    /// Whether the computer `device_id` may receive the entry.
    #[must_use]
    pub fn covers(&self, device_id: &str) -> bool {
        self.any_computer || self.computers.iter().any(|c| c == device_id)
    }

    /// Whether the scope names `device_id` and nothing else: the only
    /// scope a desktop may write.
    #[must_use]
    pub fn is_only(&self, device_id: &str) -> bool {
        !self.any_computer && self.computers.len() == 1 && self.computers[0] == device_id
    }
}

/// How an entry travels between members.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncMode {
    /// To every member its scope covers.
    #[default]
    Replicate,
    /// A credential one member refreshes, such as an OAuth refresh token
    /// the provider replaces on use: only `refresh_owner` holds it, and
    /// others borrow short leases from it, so two devices never sign each
    /// other out.
    BrokeredLease { refresh_owner: String },
    /// Never leaves this device.
    LocalOnly,
}

/// Who put an entry in the vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CredentialOrigin {
    /// The person, from the vault UI.
    #[default]
    User,
    /// A sign-in Sheprd saved itself, never offered to an agent's request.
    Sheprd { feature: String, account: String },
}

/// Where a delivery went on its computer.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryTarget {
    /// The computer itself, as for `env` or `keychain:`.
    Computer,
    /// A worktree on it, by path.
    Workspace(String),
}

/// Whether a delivery record notes a write or its removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Written,
    Removed,
}

/// Where a value went: one place on one computer, with the generation the
/// daemon numbered that write or removal, and the receipt it signed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryRecord {
    pub entry_id: String,
    /// The computer's device id.
    pub computer: String,
    pub target: DeliveryTarget,
    /// The writer's destination (`env`, `env-file:.env.local`, ...).
    pub dest: String,
    pub generation: u64,
    pub state: DeliveryState,
    /// Unix seconds.
    pub at: u64,
    /// The daemon's signed receipt, standard base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<String>,
}

impl DeliveryRecord {
    /// The place this record is about: two records with the same location
    /// describe the same copy.
    #[must_use]
    pub fn location(&self) -> (&str, &str, &DeliveryTarget, &str) {
        (&self.entry_id, &self.computer, &self.target, &self.dest)
    }

    /// The bytes the computer's daemon signs for this record, so a member
    /// cannot invent a record naming another computer.
    #[must_use]
    pub fn signed_payload(&self) -> Vec<u8> {
        let target = match &self.target {
            DeliveryTarget::Computer => "computer".to_owned(),
            DeliveryTarget::Workspace(path) => format!("workspace:{path}"),
        };
        let state = match self.state {
            DeliveryState::Written => "written",
            DeliveryState::Removed => "removed",
        };
        format!(
            "sheprd.vault.receipt.v1\0{}\0{}\0{target}\0{}\0{}\0{state}",
            self.entry_id, self.computer, self.dest, self.generation
        )
        .into_bytes()
    }
}

/// One secret's record. `sealed` is under the device's own vault key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_destination: Option<String>,
    /// Unix seconds.
    pub created: u64,
    /// Unix seconds; drives the rotation prompt.
    pub updated: u64,
    pub sealed: String,
    #[serde(default)]
    pub origin: CredentialOrigin,
    #[serde(default)]
    pub sync: SyncMode,
    #[serde(default)]
    pub deliveries: Vec<DeliveryRecord>,
}

impl Entry {
    /// Checks the name, label, and note limits.
    pub fn validate(&self) -> Result<()> {
        validate_name(&self.name)?;
        validate_label(&self.label)?;
        validate_note(&self.note)
    }
}

/// The records file's contents: `{"version": 1, "entries": [...]}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Records {
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<Entry>,
}

impl Default for Records {
    fn default() -> Self {
        Self {
            version: 1,
            entries: Vec::new(),
        }
    }
}

impl Records {
    /// Checks the version, every entry's limits, unique names and ids, and
    /// the entry count.
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(Error::UnsupportedVersion {
                version: self.version,
            });
        }
        if self.entries.len() > MAX_ENTRIES {
            return Err(Error::TooManyEntries { limit: MAX_ENTRIES });
        }
        let mut names = std::collections::BTreeSet::new();
        let mut ids = std::collections::BTreeSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !names.insert(entry.name.as_str()) || !ids.insert(entry.id.as_str()) {
                return Err(Error::DuplicateName {
                    name: entry.name.clone(),
                });
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}

/// A name: `[A-Za-z_][A-Za-z0-9_]*`, 1 to 128 bytes, the writer's rule.
pub fn validate_name(name: &str) -> Result<()> {
    crate::writer::validate_key(name).map_err(|_| Error::InvalidName)
}

/// A value: non-blank text of at most [`crate::LIMIT`] bytes.
pub fn validate_value(value: &SecretString) -> Result<()> {
    let text = value.expose_secret();
    if text.trim().is_empty() || text.len() > crate::LIMIT {
        return Err(Error::InvalidValue {
            limit: crate::LIMIT,
        });
    }
    Ok(())
}

/// A label: at most [`MAX_LABEL`] characters.
pub fn validate_label(label: &str) -> Result<()> {
    if label.chars().count() > MAX_LABEL {
        return Err(Error::InvalidLabel { limit: MAX_LABEL });
    }
    Ok(())
}

/// A note: at most [`MAX_NOTE`] bytes.
pub fn validate_note(note: &str) -> Result<()> {
    if note.len() > MAX_NOTE {
        return Err(Error::InvalidNote { limit: MAX_NOTE });
    }
    Ok(())
}
