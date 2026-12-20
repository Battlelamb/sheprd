//! A member's vault recipient key (`docs/mobile-secret-vault-plan.md`,
//! Syncing between devices): the public half of its X-Wing key, which
//! other members seal vault updates to.
//!
//! It travels in its own operation, [`super::Body::VaultKey`], so bundles
//! and every state without one keep their bytes. Builds before
//! [`VAULT_KEY_LEVEL`] refuse that operation and a state holding a key,
//! so a member publishes one only once every live member runs that level.
//!
//! The record carries the member's own signature over its key, so a state
//! a checkpoint hands over proves each key without the operation that set
//! it: a compromised checkpoint signer cannot slip in a key of its own for
//! another member.

use super::{
    DOMAIN, Error, FleetId, MemberId, Result,
    body::RawSignature,
    wire::{Reader, Writer},
};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey, signature::Signer, signature::Verifier};

/// An ML-KEM-768 encapsulation key.
pub const VAULT_MLKEM_KEY_LEN: usize = 1184;
/// An X25519 public key.
pub const VAULT_X25519_KEY_LEN: usize = 32;
/// An X-Wing public key: ML-KEM-768 then X25519.
pub const VAULT_KEY_LEN: usize = VAULT_MLKEM_KEY_LEN + VAULT_X25519_KEY_LEN;
/// The [`super::exchange::LEVEL`] that reads vault keys.
pub const VAULT_KEY_LEVEL: u8 = 4;

/// What a member signs over its vault key, after [`DOMAIN`].
const VAULT: &[u8] = b"/vault-key";

/// A member's vault recipient key, signed by the member.
#[derive(Clone, Eq, PartialEq)]
pub struct VaultKey {
    /// X-Wing public key, [`VAULT_KEY_LEN`] bytes.
    pub key: Vec<u8>,
    /// Goes up with each new key the member publishes; the highest wins.
    pub rev: u64,
    /// The member's fleet key over [`VaultKey::message`].
    pub signature: RawSignature,
}

impl std::fmt::Debug for VaultKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VaultKey")
            .field("len", &self.key.len())
            .field("rev", &self.rev)
            .finish_non_exhaustive()
    }
}

impl VaultKey {
    /// Signs `key` at `rev` as `member` of `fleet`.
    pub fn sign(
        fleet: &FleetId,
        member: &MemberId,
        key: Vec<u8>,
        rev: u64,
        signing: &SigningKey,
    ) -> Result<Self> {
        check_key(&key)?;
        let message = message(fleet, member, &key, rev);
        let signature: Signature = signing.sign(&message);
        let signature = signature
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| Error::Signature)?;
        Ok(Self {
            key,
            rev,
            signature,
        })
    }

    /// Whether `member`, whose fleet key is `verifying`, signed it.
    pub fn verify(
        &self,
        fleet: &FleetId,
        member: &MemberId,
        verifying: &VerifyingKey,
    ) -> Result<()> {
        check_key(&self.key)?;
        let signature = Signature::from_slice(&self.signature).map_err(|_| Error::Signature)?;
        verifying
            .verify(&message(fleet, member, &self.key, self.rev), &signature)
            .map_err(|_| Error::Signature)
    }

    /// The X25519 half.
    #[must_use]
    pub fn x25519(&self) -> &[u8] {
        &self.key[VAULT_MLKEM_KEY_LEN..]
    }

    /// The ML-KEM-768 half.
    #[must_use]
    pub fn mlkem(&self) -> &[u8] {
        &self.key[..VAULT_MLKEM_KEY_LEN]
    }

    pub(super) fn write(&self, writer: &mut Writer) -> Result<()> {
        check_key(&self.key)?;
        writer.raw(&self.key);
        writer.u64(self.rev);
        writer.raw(&self.signature);
        Ok(())
    }

    pub(super) fn read(reader: &mut Reader<'_>) -> Result<Self> {
        let key = reader.raw(VAULT_KEY_LEN)?.to_vec();
        Ok(Self {
            key,
            rev: reader.u64()?,
            signature: reader.array()?,
        })
    }
}

fn message(fleet: &FleetId, member: &MemberId, key: &[u8], rev: u64) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.raw(DOMAIN);
    writer.raw(VAULT);
    writer.raw(&fleet.0);
    writer.raw(&member.0);
    writer.u64(rev);
    writer.raw(key);
    writer.into_bytes()
}

/// Exactly [`VAULT_KEY_LEN`] bytes, and not all zero in either half.
pub fn check_key(key: &[u8]) -> Result<()> {
    if key.len() != VAULT_KEY_LEN {
        return Err(Error::Bounds);
    }
    let (mlkem, x25519) = key.split_at(VAULT_MLKEM_KEY_LEN);
    if mlkem.iter().all(|byte| *byte == 0) || x25519.iter().all(|byte| *byte == 0) {
        return Err(Error::Invalid);
    }
    Ok(())
}
