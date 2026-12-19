//! The value seal, format version 1: AES-256-GCM under the 32-byte vault
//! key, a random 12-byte nonce, associated data
//! `sheprd.vault.value.v1 0x00 id 0x00 name`, stored as standard base64 of
//! `nonce || ciphertext || tag`. A value moved to another record or renamed
//! fails to open. The iOS and Android vaults check the same vectors.

use super::{Error, Result, model::validate_value};
use aes_gcm::{
    Aes256Gcm, KeyInit as _,
    aead::{Aead as _, Payload},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString};
use std::fmt;
use zeroize::Zeroizing;

/// The nonce's length, in bytes.
pub const NONCE_LEN: usize = 12;
/// The authentication tag's length, in bytes.
pub const TAG_LEN: usize = 16;
/// What every value's associated data starts with.
const VALUE_CONTEXT: &[u8] = b"sheprd.vault.value.v1";

/// The 32-byte key every value in one device's vault is sealed under.
/// Zeroized on drop and never shown by `Debug`.
#[derive(Clone)]
pub struct VaultKey(Zeroizing<[u8; 32]>);

impl VaultKey {
    /// A fresh random key.
    pub fn generate() -> Result<Self> {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(Error::Random)?;
        Ok(Self(key))
    }

    /// Takes the key's bytes, which the caller's copy should then forget.
    #[must_use]
    pub fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }

    /// Reads a key from a slice of exactly 32 bytes.
    pub fn from_slice(bytes: &[u8]) -> Result<Self> {
        let mut key = Zeroizing::new([0; 32]);
        if bytes.len() != key.len() {
            return Err(Error::Open);
        }
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }

    /// The key's bytes, for wrapping it under an unlock method.
    #[must_use]
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultKey([REDACTED])")
    }
}

/// Seals `value` for the record `id` named `name` with a fresh nonce.
pub fn seal_value(key: &VaultKey, id: &str, name: &str, value: &SecretString) -> Result<String> {
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(Error::Random)?;
    seal_value_with_nonce(key, id, name, value, &nonce)
}

/// Seals `value` with the given nonce; production uses [`seal_value`],
/// which picks a fresh one. Reusing a nonce under one key breaks the seal.
pub fn seal_value_with_nonce(
    key: &VaultKey,
    id: &str,
    name: &str,
    value: &SecretString,
    nonce: &[u8; NONCE_LEN],
) -> Result<String> {
    validate_value(value)?;
    let sealed = seal_bytes(
        key.expose(),
        &value_aad(id, name),
        value.expose_secret().as_bytes(),
        nonce,
    )?;
    Ok(STANDARD.encode(sealed))
}

/// Opens a value [`seal_value`] sealed for the record `id` named `name`.
pub fn open_value(key: &VaultKey, id: &str, name: &str, sealed: &str) -> Result<SecretString> {
    let bytes = STANDARD.decode(sealed).map_err(Error::Encoding)?;
    let plain = open_bytes(key.expose(), &value_aad(id, name), &bytes)?;
    let text = std::str::from_utf8(&plain).map_err(|_| Error::Open)?;
    Ok(SecretString::from(text))
}

fn value_aad(id: &str, name: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(VALUE_CONTEXT.len() + id.len() + name.len() + 2);
    aad.extend_from_slice(VALUE_CONTEXT);
    aad.push(0);
    aad.extend_from_slice(id.as_bytes());
    aad.push(0);
    aad.extend_from_slice(name.as_bytes());
    aad
}

/// `nonce || AES-256-GCM(plaintext) || tag` under `key` with `aad`.
pub(super) fn seal_bytes(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
    nonce: &[u8; NONCE_LEN],
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| Error::Seal)?;
    let ciphertext = cipher
        .encrypt(
            nonce.into(),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| Error::Seal)?;
    let mut sealed = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    sealed.extend_from_slice(nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

/// [`seal_bytes`] with a fresh random nonce.
pub(super) fn seal_random(key: &[u8; 32], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(Error::Random)?;
    seal_bytes(key, aad, plaintext, &nonce)
}

/// Opens what [`seal_bytes`] sealed; the plaintext is wiped on drop.
pub(super) fn open_bytes(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if sealed.len() < NONCE_LEN + TAG_LEN {
        return Err(Error::Open);
    }
    let (nonce, ciphertext) = sealed.split_at(NONCE_LEN);
    let nonce: &[u8; NONCE_LEN] = nonce.try_into().map_err(|_| Error::Open)?;
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| Error::Open)?;
    cipher
        .decrypt(
            nonce.into(),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Open)
}
