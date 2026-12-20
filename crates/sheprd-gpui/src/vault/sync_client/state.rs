//! What the sync client remembers between runs, in
//! `<config_dir>/vault/sync-state.enc` (`0600`): sequence numbers each way,
//! envelopes not yet posted, the resync flag, the last outcome, and every
//! update applied, so the version trees are rebuilt on the next run.
//!
//! The file is sealed under the metadata key. A logged update's value is
//! sealed again under the vault key, so the metadata key alone, which
//! lists entries without an unlock, never opens a value.

use super::super::error::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString, zeroize::Zeroizing};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sheprd_credentials::vault::{
    EntryUpdate, MetadataKey, ProposalReason, Replica, Revocation, Role, VaultKey, open_value,
    seal_value,
};
use sheprd_remote_control::control::vault::sync::SyncEnvelope;
use std::{collections::BTreeMap, path::Path};

/// The state file's name in the vault directory.
pub(crate) const FILE: &str = "sync-state.enc";
/// The largest state file read back.
const FILE_LIMIT: usize = 96 * 1024 * 1024;
/// Base64 characters sealed per part, under the vault's value limit.
const PART: usize = 48 * 1024;
/// Updates remembered at most; the oldest go first.
pub(crate) const MAX_LOG: usize = 20_000;
/// Envelopes waiting to be posted at most; the oldest go first, and their
/// recipient asks for a resync when it sees the gap.
pub(crate) const MAX_OUTBOUND: usize = 4_096;
const STATE_ID: &str = "sync-state";

/// A role, as the file stores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleTag {
    Phone,
    Desktop,
    Headless,
}

impl From<Role> for RoleTag {
    fn from(role: Role) -> Self {
        match role {
            Role::Phone => Self::Phone,
            Role::Desktop => Self::Desktop,
            Role::Headless => Self::Headless,
        }
    }
}

impl From<RoleTag> for Role {
    fn from(role: RoleTag) -> Self {
        match role {
            RoleTag::Phone => Self::Phone,
            RoleTag::Desktop => Self::Desktop,
            RoleTag::Headless => Self::Headless,
        }
    }
}

/// One applied change, replayed into a fresh replica on load.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Logged {
    /// An entry update; an upsert's `value` is replaced by `sealed_value`.
    Update {
        from: String,
        role: RoleTag,
        update: Value,
    },
    /// A compacted head saved when the log reached [`MAX_LOG`]; restored
    /// directly into the version tree without requiring pruned ancestors.
    Checkpoint { update: Value },
    /// An update that was waiting on a missing parent when the log compacted,
    /// kept with its sender and role so desktop scope checks still run once
    /// the parent arrives.
    Waiting {
        from: String,
        role: RoleTag,
        update: Value,
    },
    Revocation {
        from: String,
        role: RoleTag,
        revocation: Revocation,
    },
}

fn seal_logged(update: &EntryUpdate, key: &VaultKey) -> Result<Value> {
    let mut json = serde_json::to_value(update).map_err(|_| Error::SyncState)?;
    if let Some(body) = json.get_mut("body").and_then(Value::as_object_mut)
        && let Some(Value::String(value)) = body.remove("value")
    {
        let value = SecretString::from(value);
        let sealed = seal_value(key, &update.entry_id, &aad(update), &value)?;
        body.insert("sealed_value".to_owned(), Value::String(sealed));
    }
    Ok(json)
}

impl Logged {
    /// Logs `update`, sealing its value under `key`.
    pub(crate) fn update(
        from: &str,
        role: Role,
        update: &EntryUpdate,
        key: &VaultKey,
    ) -> Result<Self> {
        Ok(Self::Update {
            from: from.to_owned(),
            role: role.into(),
            update: seal_logged(update, key)?,
        })
    }

    /// Saves a compacted tree head, sealing its value under `key`.
    pub(crate) fn checkpoint(update: &EntryUpdate, key: &VaultKey) -> Result<Self> {
        Ok(Self::Checkpoint {
            update: seal_logged(update, key)?,
        })
    }

    /// Saves a waiting out-of-order update across compaction, sealing its value
    /// under `key`.
    pub(crate) fn waiting(
        from: &str,
        role: Role,
        update: &EntryUpdate,
        key: &VaultKey,
    ) -> Result<Self> {
        Ok(Self::Waiting {
            from: from.to_owned(),
            role: role.into(),
            update: seal_logged(update, key)?,
        })
    }
}

/// The update a [`Logged::Update`] holds, its value opened with `key`.
pub(crate) fn open_logged(update: &Value, key: &VaultKey) -> Result<EntryUpdate> {
    let mut json = update.clone();
    let sealed = json
        .get_mut("body")
        .and_then(Value::as_object_mut)
        .and_then(|body| body.remove("sealed_value"));
    let mut parsed: Value = json;
    if let Some(Value::String(sealed)) = sealed {
        // Read the id and version first: they are the value's AAD.
        let shell: EntryUpdateShell =
            serde_json::from_value(parsed.clone()).map_err(|_| Error::SyncState)?;
        let value = open_value(key, &shell.entry_id, &shell.aad(), &sealed)?;
        if let Some(body) = parsed.get_mut("body").and_then(Value::as_object_mut) {
            body.insert(
                "value".to_owned(),
                Value::String(value.expose_secret().to_owned()),
            );
        }
    }
    serde_json::from_value(parsed).map_err(|_| Error::SyncState)
}

#[derive(Deserialize)]
struct EntryUpdateShell {
    entry_id: String,
    version: sheprd_credentials::vault::Version,
}

impl EntryUpdateShell {
    fn aad(&self) -> String {
        format!("{}:{}", self.version.counter, self.version.member)
    }
}

fn aad(update: &EntryUpdate) -> String {
    format!("{}:{}", update.version.counter, update.version.member)
}

/// How the last sync went, for Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LastSync {
    pub(crate) at_secs: u64,
    pub(crate) ok: bool,
    pub(crate) pushed: usize,
    pub(crate) pulled: usize,
}

/// Everything the file holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SyncState {
    /// The member id this state belongs to; a new id starts afresh.
    pub(crate) me: String,
    /// The last sequence number sent to each recipient.
    #[serde(default)]
    pub(crate) sent_seq: BTreeMap<String, u64>,
    /// The last sequence number applied from each sender.
    #[serde(default)]
    pub(crate) applied_seq: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) log: Vec<Logged>,
    /// Sealed and numbered, not yet taken by a daemon.
    #[serde(default)]
    pub(crate) outbound: Vec<SyncEnvelope>,
    /// A gap or an expired outbox: a snapshot is needed.
    #[serde(default)]
    pub(crate) resync_required: bool,
    /// A snapshot was asked for and has not arrived.
    #[serde(default)]
    pub(crate) resync_requested: bool,
    #[serde(default)]
    pub(crate) last: Option<LastSync>,
}

impl SyncState {
    pub(crate) fn new(me: &str) -> Self {
        Self {
            me: me.to_owned(),
            ..Self::default()
        }
    }

    /// Keeps the log and the outbox within their bounds. When the log passes
    /// `max_log`, compacts `replica`'s current heads, waiting updates, staged
    /// proposals, and revocations into recoverable records instead of dropping
    /// ancestors or pending out-of-order updates.
    pub(crate) fn compact(
        &mut self,
        replica: &Replica,
        key: &VaultKey,
        max_log: usize,
    ) -> Result<()> {
        if self.log.len() > max_log {
            let mut compacted = Vec::new();
            for head in replica.all_heads() {
                compacted.push(Logged::checkpoint(head, key)?);
            }
            for (waiting, role) in replica.waiting_updates() {
                compacted.push(Logged::waiting(
                    &waiting.version.member,
                    role,
                    waiting,
                    key,
                )?);
            }
            for proposal in replica.proposals() {
                let role = match proposal.reason {
                    ProposalReason::FromDesktop => Role::Desktop,
                    ProposalReason::NameConflict => Role::Phone,
                };
                compacted.push(Logged::update(&proposal.from, role, &proposal.update, key)?);
            }
            for revocation in replica.revocations() {
                compacted.push(Logged::Revocation {
                    from: revocation.version.member.clone(),
                    role: RoleTag::Phone,
                    revocation: revocation.clone(),
                });
            }
            self.log = compacted;
        }
        self.bound_outbound();
        Ok(())
    }

    pub(crate) fn bound_outbound(&mut self) {
        if self.outbound.len() > MAX_OUTBOUND {
            let over = self.outbound.len() - MAX_OUTBOUND;
            self.outbound.drain(..over);
        }
    }

    /// Reads the state in `dir`; `None` when there is none yet. Blocking.
    pub(crate) fn load(dir: &Path, metadata: &MetadataKey) -> Result<Option<Self>> {
        let path = dir.join(FILE);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Error::Io(error)),
        };
        if bytes.len() > FILE_LIMIT {
            return Err(Error::SyncState);
        }
        let file: SealedFile = serde_json::from_slice(&bytes).map_err(|_| Error::SyncState)?;
        if file.version != 1 {
            return Err(Error::SyncState);
        }
        let key = state_key(metadata);
        let total = file.parts.len();
        let mut encoded = Zeroizing::new(String::new());
        for (index, part) in file.parts.iter().enumerate() {
            let opened = open_value(&key, STATE_ID, &part_name(index, total), part)?;
            encoded.push_str(opened.expose_secret());
        }
        let json = Zeroizing::new(
            STANDARD
                .decode(encoded.as_bytes())
                .map_err(|_| Error::SyncState)?,
        );
        serde_json::from_slice(&json)
            .map(Some)
            .map_err(|_| Error::SyncState)
    }

    /// Replaces the state in `dir`, owner only. Blocking.
    pub(crate) fn save(&self, dir: &Path, metadata: &MetadataKey) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_vec(self).map_err(|_| Error::SyncState)?);
        let encoded = Zeroizing::new(STANDARD.encode(&*json));
        let key = state_key(metadata);
        let chunks: Vec<&str> = encoded
            .as_bytes()
            .chunks(PART)
            .map(|chunk| std::str::from_utf8(chunk).map_err(|_| Error::SyncState))
            .collect::<Result<_>>()?;
        let total = chunks.len();
        let parts = chunks
            .into_iter()
            .enumerate()
            .map(|(index, chunk)| {
                let part = SecretString::from(chunk.to_owned());
                seal_value(&key, STATE_ID, &part_name(index, total), &part).map_err(Error::from)
            })
            .collect::<Result<Vec<_>>>()?;
        let file =
            serde_json::to_vec(&SealedFile { version: 1, parts }).map_err(|_| Error::SyncState)?;
        sheprd_credentials::writer::ensure_private_dir(dir)
            .map_err(sheprd_credentials::vault::Error::from)?;
        super::super::backend::write_private(dir, &dir.join(FILE), &file)
    }
}

/// The file: the state's base64, sealed in numbered parts so none can be
/// dropped, reordered, or moved.
#[derive(Serialize, Deserialize)]
struct SealedFile {
    version: u32,
    parts: Vec<String>,
}

fn part_name(index: usize, total: usize) -> String {
    format!("{index}/{total}")
}

/// The metadata key, as the value seal takes it.
fn state_key(metadata: &MetadataKey) -> VaultKey {
    VaultKey::from_bytes(Zeroizing::new(*metadata.expose()))
}
