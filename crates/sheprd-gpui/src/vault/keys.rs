//! Where the desktop vault keeps what opens it: the metadata key (lists
//! entries, never a value), the platform keyring unlock method's secret,
//! and the vault key wrapped for each enrolled method. All three live in
//! Sheprd's credential store for this build (`Store::for_policy(false)`):
//! the macOS Keychain, the Secret Service, Credential Manager, or a
//! private `0600` file in the vault directory. Every call blocks.
// Unit tests use `MemorySource`, never the person's keyring.
#![cfg_attr(test, allow(dead_code))]

use super::error::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString, zeroize::Zeroizing};
use sheprd_credentials::{Entry, Store};
use std::path::PathBuf;

/// The longest wrappers record: a few methods of a few hundred bytes.
const WRAPPERS_LIMIT: usize = 16 * 1024;

/// One saved item the vault needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Slot {
    /// 32 bytes, base64: seals the records list.
    Metadata,
    /// 32 bytes, base64: the platform keyring method's secret.
    Unlock,
    /// JSON `KeyWrappers`: the vault key wrapped per method.
    Wrappers,
}

/// Reads and writes the vault's slots. Blocking.
pub(crate) trait KeySource: Send + Sync {
    fn read(&self, slot: Slot) -> Result<Option<SecretString>>;
    fn write(&self, slot: Slot, value: &SecretString) -> Result<()>;
}

/// The build's credential store.
pub(crate) struct KeyringSource {
    store: Store,
    dir: PathBuf,
}

impl KeyringSource {
    pub(crate) fn new(dir: PathBuf) -> Self {
        Self {
            store: Store::for_policy(false),
            dir,
        }
    }
}

const METADATA: Entry<Error> = Entry {
    service: "sheprd-vault",
    account: "metadata-key",
    label: "Sheprd vault metadata key",
    file: c"vault-metadata-key",
    validate: validate_key,
};
const UNLOCK: Entry<Error> = Entry {
    service: "sheprd-vault",
    account: "unlock-secret",
    label: "Sheprd vault unlock secret",
    file: c"vault-unlock-secret",
    validate: validate_key,
};
const WRAPPERS: Entry<Error> = Entry {
    service: "sheprd-vault",
    account: "key-wrappers",
    label: "Sheprd vault key wrappers",
    file: c"vault-key-wrappers",
    validate: validate_wrappers,
};

fn entry(slot: Slot) -> &'static Entry<Error> {
    match slot {
        Slot::Metadata => &METADATA,
        Slot::Unlock => &UNLOCK,
        Slot::Wrappers => &WRAPPERS,
    }
}

impl KeySource for KeyringSource {
    fn read(&self, slot: Slot) -> Result<Option<SecretString>> {
        sheprd_credentials::read_entry(self.store, entry(slot), &self.dir)
    }

    fn write(&self, slot: Slot, value: &SecretString) -> Result<()> {
        sheprd_credentials::writer::ensure_private_dir(&self.dir)
            .map_err(sheprd_credentials::vault::Error::from)?;
        sheprd_credentials::save_entry(self.store, entry(slot), &self.dir, Some(value))
    }
}

fn validate_key(value: &SecretString) -> Result<()> {
    decode_key(value).map(drop)
}

fn validate_wrappers(value: &SecretString) -> Result<()> {
    if value.expose_secret().len() > WRAPPERS_LIMIT {
        return Err(Error::CorruptKey);
    }
    Ok(())
}

/// A slot's 32 bytes.
pub(crate) fn decode_key(value: &SecretString) -> Result<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(
        STANDARD
            .decode(value.expose_secret().trim())
            .map_err(|_| Error::CorruptKey)?,
    );
    let mut key = Zeroizing::new([0; 32]);
    if bytes.len() != key.len() {
        return Err(Error::CorruptKey);
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

pub(crate) fn encode_key(key: &[u8; 32]) -> SecretString {
    SecretString::from(STANDARD.encode(key))
}

/// Slots in memory, for tests.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemorySource {
    slots: std::sync::Mutex<std::collections::BTreeMap<Slot, String>>,
}

#[cfg(test)]
impl KeySource for MemorySource {
    fn read(&self, slot: Slot) -> Result<Option<SecretString>> {
        let slots = self
            .slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(slots
            .get(&slot)
            .map(|value| SecretString::from(value.clone())))
    }

    fn write(&self, slot: Slot, value: &SecretString) -> Result<()> {
        self.slots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(slot, value.expose_secret().to_owned());
        Ok(())
    }
}
