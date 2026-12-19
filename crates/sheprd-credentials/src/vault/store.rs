//! The desktop vault on disk, in an owner-only directory:
//!
//! - `records.enc`: the records file (`{"version": 1, "entries": [...]}`)
//!   sealed under the device's metadata key, so listing and matching names
//!   needs no unlock. Each value inside stays sealed under the vault key.
//! - `recipient.enc`: the vault recipient key pair, under the metadata
//!   key; its secret half is sealed again under the vault key.
//! - `pending.enc`: Sheprd's own credentials saved while the vault was
//!   locked, each sealed to the recipient public key, which needs no
//!   unlock. [`VaultStore::absorb_pending`] makes them entries at the next
//!   unlock.
//!
//! Every file is `0600`, replaced whole through a temporary file, fsync,
//! and rename.

use super::{
    Error, Result,
    fsio::{ensure_private_dir, read_private, replace_private},
    model::{
        CredentialOrigin, Entry, MAX_ENTRIES, Records, Scope, SyncMode, validate_label,
        validate_name, validate_note, validate_value,
    },
    seal::{VaultKey, open_bytes, open_value, seal_random, seal_value},
    xwing::{self, XWingPublicKey, XWingSecretKey},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};
use zeroize::Zeroizing;

const RECORDS: &str = "records.enc";
const RECIPIENT: &str = "recipient.enc";
const PENDING: &str = "pending.enc";
const RECORDS_AAD: &[u8] = b"sheprd.vault.records.v1";
const RECIPIENT_AAD: &[u8] = b"sheprd.vault.recipient.v1";
const RECIPIENT_SECRET_AAD: &[u8] = b"sheprd.vault.recipient.secret.v1";
const PENDING_AAD: &[u8] = b"sheprd.vault.pending.v1";
const PENDING_VALUE_INFO: &str = "sheprd.vault.pending.value.v1";
/// A full vault: 1,000 entries of 64 KiB, in base64, with room for metadata.
const RECORDS_LIMIT: usize = 96 * 1024 * 1024;
const SMALL_LIMIT: usize = 64 * 1024;
const PENDING_LIMIT: usize = 32 * 1024 * 1024;
/// The most credentials waiting for an unlock.
const MAX_PENDING: usize = 256;

// Workers may open separate handles to the same vault. Serialize queue
// rewrites with absorption and sign-out so a stale snapshot cannot put a
// removed credential back or drop a concurrent save.
static MUTATION: Mutex<()> = Mutex::new(());

/// The device's metadata key: opens the records list, never a value. Kept
/// in the platform store, available without presence.
#[derive(Clone)]
pub struct MetadataKey(Zeroizing<[u8; 32]>);

impl MetadataKey {
    pub fn generate() -> Result<Self> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(Error::Random)?;
        Ok(Self(key))
    }

    #[must_use]
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for MetadataKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MetadataKey([REDACTED])")
    }
}

/// What a new or updated entry holds besides its value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewEntry {
    pub name: String,
    pub label: String,
    pub note: String,
    pub scope: Scope,
    pub default_destination: Option<String>,
    pub origin: CredentialOrigin,
    pub sync: SyncMode,
}

/// A credential saved while the vault was locked, sealed to the recipient
/// key. Holds no readable value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSeal {
    pub id: String,
    pub name: String,
    pub origin: CredentialOrigin,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub sync: SyncMode,
    pub created: u64,
    /// Standard base64 of the X-Wing seal.
    pub sealed: String,
}

/// What [`VaultStore::absorb_pending`] did, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Absorbed {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    /// Names an entry from another origin already has: left in the queue
    /// for the person to settle.
    pub conflicts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct PendingFile {
    version: u32,
    pending: Vec<PendingSeal>,
}

#[derive(Serialize, Deserialize)]
struct RecipientFile {
    public: String,
    secret: String,
}

/// A vault directory and the metadata key its files are sealed under.
#[derive(Clone)]
pub struct VaultStore {
    dir: PathBuf,
    metadata: MetadataKey,
}

impl fmt::Debug for VaultStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultStore")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl VaultStore {
    /// The vault in `dir`, created owner-only if missing.
    pub fn open(dir: &Path, metadata: MetadataKey) -> Result<Self> {
        ensure_private_dir(dir)?;
        Ok(Self {
            dir: dir.to_path_buf(),
            metadata,
        })
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every record; an empty vault when there is no file yet.
    pub fn load(&self) -> Result<Records> {
        let Some(json) = self.read_sealed(RECORDS, RECORDS_AAD, RECORDS_LIMIT)? else {
            return Ok(Records::default());
        };
        let records: Records = serde_json::from_slice(&json).map_err(Error::Format)?;
        records.validate()?;
        Ok(records)
    }

    /// Replaces every record after checking them.
    pub fn save(&self, records: &Records) -> Result<()> {
        records.validate()?;
        let json = Zeroizing::new(serde_json::to_vec(records).map_err(Error::Format)?);
        self.write_sealed(RECORDS, RECORDS_AAD, &json)
    }

    /// The entry named `name`, without its value.
    pub fn find(&self, name: &str) -> Result<Option<Entry>> {
        Ok(self.load()?.by_name(name).cloned())
    }

    /// Adds `entry` with `value`, or updates the entry already named so,
    /// keeping its id. `now` is Unix seconds.
    pub fn put(
        &self,
        key: &VaultKey,
        entry: NewEntry,
        value: &SecretString,
        now: u64,
    ) -> Result<Entry> {
        check_new(&entry)?;
        validate_value(value)?;
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records = self.load()?;
        let saved = upsert(&mut records, key, entry, value, None, now)?;
        self.save(&records)?;
        Ok(saved)
    }

    /// Adds `entry` as a new entry; refuses a name another entry already
    /// has, so adding never overwrites a secret.
    pub fn add(
        &self,
        key: &VaultKey,
        entry: NewEntry,
        value: &SecretString,
        now: u64,
    ) -> Result<Entry> {
        check_new(&entry)?;
        validate_value(value)?;
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records = self.load()?;
        if records.by_name(&entry.name).is_some() {
            return Err(Error::DuplicateName { name: entry.name });
        }
        let saved = upsert(&mut records, key, entry, value, None, now)?;
        self.save(&records)?;
        Ok(saved)
    }

    /// Updates the entry named `previous` in place, under `entry.name`:
    /// its id and created time stay, so the rename is one change to one
    /// entry. Refuses a name another entry already has. `None` when there
    /// is no entry `previous`.
    pub fn rename_and_put(
        &self,
        key: &VaultKey,
        previous: &str,
        entry: NewEntry,
        value: &SecretString,
        now: u64,
    ) -> Result<Option<Entry>> {
        check_new(&entry)?;
        validate_value(value)?;
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records = self.load()?;
        let Some(index) = records.entries.iter().position(|e| e.name == previous) else {
            return Ok(None);
        };
        if records
            .entries
            .iter()
            .enumerate()
            .any(|(other, held)| other != index && held.name == entry.name)
        {
            return Err(Error::DuplicateName { name: entry.name });
        }
        let held = &mut records.entries[index];
        held.sealed = seal_value(key, &held.id, &entry.name, value)?;
        held.name = entry.name;
        held.label = entry.label;
        held.note = entry.note;
        held.scope = entry.scope;
        held.default_destination = entry.default_destination;
        held.origin = entry.origin;
        held.sync = entry.sync;
        held.updated = now;
        let saved = held.clone();
        self.save(&records)?;
        Ok(Some(saved))
    }

    /// The value of the entry named `name`.
    pub fn reveal(&self, key: &VaultKey, name: &str) -> Result<Option<SecretString>> {
        self.load()?
            .by_name(name)
            .map(|entry| open_value(key, &entry.id, &entry.name, &entry.sealed))
            .transpose()
    }

    /// Removes the entry named `name`: false when there was none.
    pub fn remove(&self, name: &str) -> Result<bool> {
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let mut records = self.load()?;
        let before = records.entries.len();
        records.entries.retain(|entry| entry.name != name);
        if records.entries.len() == before {
            return Ok(false);
        }
        self.save(&records)?;
        Ok(true)
    }

    /// The recipient public key, readable while locked.
    pub fn recipient_public(&self) -> Result<Option<XWingPublicKey>> {
        let Some(file) = self.recipient_file()? else {
            return Ok(None);
        };
        let bytes = STANDARD.decode(&file.public).map_err(Error::Encoding)?;
        XWingPublicKey::from_bytes(&bytes).map(Some)
    }

    /// The recipient key pair, made on the first unlock that asks for it.
    pub fn ensure_recipient(&self, key: &VaultKey) -> Result<XWingSecretKey> {
        if self.recipient_file()?.is_some() {
            return self.recipient_secret(key);
        }
        let secret = XWingSecretKey::generate()?;
        let sealed = seal_random(key.expose(), RECIPIENT_SECRET_AAD, &secret.to_bytes())?;
        let file = RecipientFile {
            public: STANDARD.encode(secret.public().to_bytes()),
            secret: STANDARD.encode(sealed),
        };
        let json = serde_json::to_vec(&file).map_err(Error::Format)?;
        self.write_sealed(RECIPIENT, RECIPIENT_AAD, &json)?;
        Ok(secret)
    }

    /// The recipient secret key, which needs the vault key.
    pub fn recipient_secret(&self, key: &VaultKey) -> Result<XWingSecretKey> {
        let file = self.recipient_file()?.ok_or(Error::RecipientMissing)?;
        let sealed = STANDARD.decode(&file.secret).map_err(Error::Encoding)?;
        let bytes = open_bytes(key.expose(), RECIPIENT_SECRET_AAD, &sealed)?;
        let secret = XWingSecretKey::from_bytes(&bytes)?;
        if STANDARD.encode(secret.public().to_bytes()) != file.public {
            return Err(Error::Open);
        }
        Ok(secret)
    }

    /// Saves Sheprd's own credential `name` while the vault is locked,
    /// replacing one already waiting under that name. Needs no unlock.
    pub fn enqueue_pending(
        &self,
        name: &str,
        value: &SecretString,
        origin: CredentialOrigin,
        scope: Scope,
        now: u64,
    ) -> Result<PendingSeal> {
        self.queue_pending(name, value, origin, scope, SyncMode::Replicate, now)
    }

    /// As [`Self::enqueue_pending`], with the credential's sync policy.
    /// A brokered entry holds only a fixed marker in its required value slot.
    pub fn queue_pending(
        &self,
        name: &str,
        value: &SecretString,
        origin: CredentialOrigin,
        scope: Scope,
        sync: SyncMode,
        now: u64,
    ) -> Result<PendingSeal> {
        validate_name(name)?;
        validate_value(value)?;
        let plaintext = match &sync {
            SyncMode::BrokeredLease { .. } => super::auto_capture::LEASE_MARKER,
            _ => value.expose_secret(),
        };
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let public = self.recipient_public()?.ok_or(Error::RecipientMissing)?;
        let mut pending = self.pending()?;
        if pending
            .iter()
            .any(|seal| seal.name == name && seal.origin != origin)
        {
            return Err(Error::DuplicateName {
                name: name.to_owned(),
            });
        }
        pending.retain(|seal| seal.name != name);
        if pending.len() >= MAX_PENDING {
            return Err(Error::TooManyEntries { limit: MAX_PENDING });
        }
        let id = uuid::Uuid::new_v4().to_string();
        let info = pending_info(&id, name);
        let sealed = xwing::seal_to(&public, info.as_bytes(), plaintext.as_bytes())?;
        let seal = PendingSeal {
            id,
            name: name.to_owned(),
            origin,
            scope,
            sync,
            created: now,
            sealed: STANDARD.encode(sealed),
        };
        pending.push(seal.clone());
        self.save_pending(pending)?;
        Ok(seal)
    }

    /// Sign-out while locked. Leave unrelated accounts and user entries
    /// alone even when a pending credential has a name conflict.
    pub(super) fn remove_captured(&self, name: &str, origin: &CredentialOrigin) -> Result<()> {
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let mut pending = self.pending()?;
        let before = pending.len();
        pending.retain(|seal| seal.name != name || &seal.origin != origin);
        if pending.len() != before {
            self.save_pending(pending)?;
        }
        let mut records = self.load()?;
        let before = records.entries.len();
        records
            .entries
            .retain(|entry| entry.name != name || &entry.origin != origin);
        if records.entries.len() != before {
            self.save(&records)?;
        }
        Ok(())
    }

    /// What waits for the next unlock, without values.
    pub fn pending(&self) -> Result<Vec<PendingSeal>> {
        let Some(json) = self.read_sealed(PENDING, PENDING_AAD, PENDING_LIMIT)? else {
            return Ok(Vec::new());
        };
        let file: PendingFile = serde_json::from_slice(&json).map_err(Error::Format)?;
        if file.version != 1 {
            return Err(Error::UnsupportedVersion {
                version: file.version,
            });
        }
        Ok(file.pending)
    }

    /// Makes every waiting credential a full entry, sealed under `key`. A
    /// credential whose name an entry from another origin already has
    /// stays queued and is reported as a conflict.
    pub fn absorb_pending(&self, key: &VaultKey, now: u64) -> Result<Absorbed> {
        let _guard = MUTATION.lock().unwrap_or_else(PoisonError::into_inner);
        let pending = self.pending()?;
        let mut absorbed = Absorbed::default();
        if pending.is_empty() {
            return Ok(absorbed);
        }
        let secret = self.recipient_secret(key)?;
        let mut records = self.load()?;
        let mut kept = Vec::new();
        for seal in pending {
            if records
                .by_name(&seal.name)
                .is_some_and(|entry| entry.origin != seal.origin)
            {
                absorbed.conflicts.push(seal.name.clone());
                kept.push(seal);
                continue;
            }
            let bytes = STANDARD.decode(&seal.sealed).map_err(Error::Encoding)?;
            let plain = xwing::open_from(
                &secret,
                pending_info(&seal.id, &seal.name).as_bytes(),
                &bytes,
            )?;
            let text = std::str::from_utf8(&plain).map_err(|_| Error::Open)?;
            let value = SecretString::from(text);
            let existing = records.by_name(&seal.name);
            let existed = existing.is_some();
            let entry = NewEntry {
                name: seal.name.clone(),
                // A credential rotation must preserve the person's edits.
                scope: existing.map_or(seal.scope, |e| e.scope.clone()),
                label: existing.map(|e| e.label.clone()).unwrap_or_default(),
                note: existing.map(|e| e.note.clone()).unwrap_or_default(),
                default_destination: existing.and_then(|e| e.default_destination.clone()),
                origin: seal.origin,
                sync: seal.sync,
            };
            upsert(
                &mut records,
                key,
                entry,
                &value,
                Some(seal.id),
                now.max(seal.created),
            )?;
            if existed {
                absorbed.updated.push(seal.name);
            } else {
                absorbed.added.push(seal.name);
            }
        }
        // Records first: a crash before the queue is rewritten absorbs the
        // same credentials again, which updates them in place.
        self.save(&records)?;
        self.save_pending(kept)?;
        Ok(absorbed)
    }

    fn save_pending(&self, pending: Vec<PendingSeal>) -> Result<()> {
        if pending.is_empty() {
            super::fsio::remove_private(&self.dir.join(PENDING))?;
            return Ok(());
        }
        let file = PendingFile {
            version: 1,
            pending,
        };
        let json = serde_json::to_vec(&file).map_err(Error::Format)?;
        self.write_sealed(PENDING, PENDING_AAD, &json)
    }

    fn recipient_file(&self) -> Result<Option<RecipientFile>> {
        self.read_sealed(RECIPIENT, RECIPIENT_AAD, SMALL_LIMIT)?
            .map(|json| serde_json::from_slice(&json).map_err(Error::Format))
            .transpose()
    }

    fn read_sealed(
        &self,
        name: &str,
        aad: &[u8],
        limit: usize,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        read_private(&self.dir.join(name), limit)?
            .map(|sealed| open_bytes(self.metadata.expose(), aad, &sealed))
            .transpose()
    }

    fn write_sealed(&self, name: &str, aad: &[u8], plain: &[u8]) -> Result<()> {
        let sealed = seal_random(self.metadata.expose(), aad, plain)?;
        replace_private(&self.dir.join(name), &sealed)
    }
}

fn pending_info(id: &str, name: &str) -> String {
    format!("{PENDING_VALUE_INFO}\0{id}\0{name}")
}

fn check_new(entry: &NewEntry) -> Result<()> {
    validate_name(&entry.name)?;
    validate_label(&entry.label)?;
    validate_note(&entry.note)
}

/// Sets the entry named `entry.name` to `value`, adding it with `id` (or
/// a fresh one) when there is none.
fn upsert(
    records: &mut Records,
    key: &VaultKey,
    entry: NewEntry,
    value: &SecretString,
    id: Option<String>,
    now: u64,
) -> Result<Entry> {
    if let Some(existing) = records.entries.iter_mut().find(|e| e.name == entry.name) {
        existing.sealed = seal_value(key, &existing.id, &entry.name, value)?;
        existing.label = entry.label;
        existing.note = entry.note;
        existing.scope = entry.scope;
        existing.default_destination = entry.default_destination;
        existing.origin = entry.origin;
        existing.sync = entry.sync;
        existing.updated = now;
        return Ok(existing.clone());
    }
    if records.entries.len() >= MAX_ENTRIES {
        return Err(Error::TooManyEntries { limit: MAX_ENTRIES });
    }
    let id = id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let saved = Entry {
        sealed: seal_value(key, &id, &entry.name, value)?,
        id,
        name: entry.name,
        label: entry.label,
        note: entry.note,
        scope: entry.scope,
        default_destination: entry.default_destination,
        created: now,
        updated: now,
        origin: entry.origin,
        sync: entry.sync,
        deliveries: Vec::new(),
    };
    records.entries.push(saved.clone());
    Ok(saved)
}
