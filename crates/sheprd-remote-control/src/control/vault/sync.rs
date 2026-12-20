//! Vault sync between fleet members (`docs/mobile-secret-vault-plan.md`,
//! Syncing between devices): sealed updates a member posts to any member
//! daemon, which keeps them per recipient until the recipient pulls and
//! acknowledges them.
//!
//! Daemons see sender, recipient, sequence, kind, count, and size, never
//! names or values: those are inside `ciphertext_b64`, sealed to the
//! recipient's vault key ([`crate::control::fleet::VaultKey`]). Its
//! `Debug` output shows only its length.

use crate::control::fleet::MemberId;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Envelopes one push carries.
pub const MAX_SYNC_ENVELOPES: usize = 64;
/// The largest sealed envelope, decoded: a 64 KiB segment with room to
/// spare, so a full snapshot travels as many envelopes.
pub const MAX_ENVELOPE_BYTES: usize = 1024 * 1024;
/// The largest push body.
pub const MAX_SYNC_BODY: usize = 16 * 1024 * 1024;
/// Envelopes one pull answers with at most; `more` says when there are.
pub const MAX_PULL_ENVELOPES: usize = 64;
/// Decoded ciphertext one pull answers with at most, beyond its first
/// envelope.
pub const MAX_PULL_BYTES: usize = 8 * 1024 * 1024;
/// Senders one pull or acknowledgement names: every live member.
pub const MAX_SENDERS: usize =
    crate::control::fleet::MAX_COMPUTERS + crate::control::fleet::MAX_PHONES;
/// The largest pull or acknowledgement body.
pub const MAX_QUERY_BODY: usize = 64 * 1024;
/// The longest envelope id.
pub const MAX_ENVELOPE_ID: usize = 64;

/// What an envelope holds, inside its seal.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncKind {
    /// An entry update or tombstone.
    Entry,
    /// A delivery record, with its daemon's receipt.
    Delivery,
    /// Part of a full snapshot, for a new or returning member.
    Snapshot,
    /// The recipient asks the sender for a snapshot.
    ResyncRequest,
}

/// One sealed update from one member to another.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncEnvelope {
    /// Random, chosen by the sender; the same id is the same envelope.
    pub id: String,
    /// The fleet member id that sealed it, 64 hex digits.
    pub sender_member_id: String,
    /// The fleet member id it is sealed to, 64 hex digits.
    pub recipient_member_id: String,
    /// The sender's sequence number for this recipient, from 1, one more
    /// for each envelope.
    pub seq: u64,
    /// The sender's clock, in Unix seconds.
    pub created_secs: u64,
    pub kind: SyncKind,
    /// The sealed update, standard base64.
    pub ciphertext_b64: String,
}

impl std::fmt::Debug for SyncEnvelope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SyncEnvelope")
            .field("id", &self.id)
            .field("sender_member_id", &self.sender_member_id)
            .field("recipient_member_id", &self.recipient_member_id)
            .field("seq", &self.seq)
            .field("created_secs", &self.created_secs)
            .field("kind", &self.kind)
            .field("ciphertext_len", &self.ciphertext_b64.len())
            .finish()
    }
}

/// Why an envelope is refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("the envelope id is not valid")]
    Id,
    #[error("a member id is not valid")]
    Member,
    #[error("an envelope's sender and recipient are the same")]
    SelfAddressed,
    #[error("sequence numbers start at 1")]
    Seq,
    #[error("the sealed update is empty, too large, or not base64")]
    Ciphertext,
}

impl SyncEnvelope {
    /// Checks its shape and bounds; returns the decoded ciphertext size.
    pub fn check(&self) -> Result<usize, EnvelopeError> {
        if !valid_id(&self.id) {
            return Err(EnvelopeError::Id);
        }
        let (sender, recipient) = (self.sender()?, self.recipient()?);
        if sender == recipient {
            return Err(EnvelopeError::SelfAddressed);
        }
        if self.seq == 0 {
            return Err(EnvelopeError::Seq);
        }
        ciphertext_len(&self.ciphertext_b64)
    }

    pub fn sender(&self) -> Result<MemberId, EnvelopeError> {
        member(&self.sender_member_id)
    }

    pub fn recipient(&self) -> Result<MemberId, EnvelopeError> {
        member(&self.recipient_member_id)
    }
}

/// Sealed envelopes to keep for their recipients.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPush {
    pub envelopes: Vec<SyncEnvelope>,
}

impl SyncPush {
    /// Between 1 and [`MAX_SYNC_ENVELOPES`], each well formed.
    pub fn check(&self) -> Result<(), EnvelopeError> {
        if !(1..=MAX_SYNC_ENVELOPES).contains(&self.envelopes.len()) {
            return Err(EnvelopeError::Id);
        }
        self.envelopes
            .iter()
            .try_for_each(|envelope| envelope.check().map(|_| ()))
    }
}

/// What became of a push.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPushReply {
    pub accepted: usize,
    /// Already held, or already acknowledged by the recipient.
    pub duplicate: usize,
    /// To or from a member the fleet does not list, or without a vault
    /// key: kept by no one.
    pub dropped_unknown_recipient: usize,
}

/// A recipient asks for what waits for it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPullQuery {
    /// The recipient's member id, 64 hex digits.
    pub recipient: String,
    /// The last sequence number it applied from each sender, by sender
    /// member id; a sender it does not name is from 0.
    #[serde(default)]
    pub after_seq: BTreeMap<String, u64>,
}

/// What waits for a recipient, oldest first per sender.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncPullReply {
    pub envelopes: Vec<SyncEnvelope>,
    /// Some envelope after one it asked from is gone (expired or evicted)
    /// or never arrived here: it should ask for a snapshot.
    pub resync_required: bool,
    /// More waits than one answer carries.
    #[serde(default)]
    pub more: bool,
}

/// A recipient says it applied everything through these sequence numbers.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncAck {
    pub recipient: String,
    /// By sender member id.
    pub through_seq: BTreeMap<String, u64>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SyncAckReply {
    /// Envelopes freed.
    pub freed: usize,
}

/// Reads per-sender sequence numbers keyed by member id, at most
/// [`MAX_SENDERS`] of them.
pub fn sender_seqs(seqs: &BTreeMap<String, u64>) -> Result<BTreeMap<MemberId, u64>, EnvelopeError> {
    if seqs.len() > MAX_SENDERS {
        return Err(EnvelopeError::Member);
    }
    seqs.iter()
        .map(|(sender, seq)| Ok((member(sender)?, *seq)))
        .collect()
}

/// A member id, 64 hex digits.
pub fn member(text: &str) -> Result<MemberId, EnvelopeError> {
    MemberId::from_hex(text).ok_or(EnvelopeError::Member)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ENVELOPE_ID
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The decoded size of `text`, refusing anything empty, over
/// [`MAX_ENVELOPE_BYTES`], or not base64.
fn ciphertext_len(text: &str) -> Result<usize, EnvelopeError> {
    if text.is_empty() || text.len() > MAX_ENVELOPE_BYTES.div_ceil(3) * 4 {
        return Err(EnvelopeError::Ciphertext);
    }
    let decoded = STANDARD
        .decode(text)
        .map_err(|_| EnvelopeError::Ciphertext)?;
    if decoded.is_empty() || decoded.len() > MAX_ENVELOPE_BYTES {
        return Err(EnvelopeError::Ciphertext);
    }
    Ok(decoded.len())
}
