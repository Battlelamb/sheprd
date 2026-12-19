//! Stateless vault calls. The caller supplies the sender's own secret to
//! seal and the sender's published key from the verified fleet to open.
//! An envelope must never supply its own trust anchor.

mod merge;
mod publish;

pub use merge::Merge;
pub use publish::Publish;

use crate::{Error, Result, call::answer};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sheprd_credentials::vault::{
    self, Envelope, Recipient, Sender, SyncPayload, SyncValue, XWingPublicKey, XWingSecretKey,
};
use sheprd_remote_control::control::vault::sync::{MAX_ENVELOPE_BYTES, MAX_SENDERS};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

fn decode(text: &str, limit: usize) -> Result<Vec<u8>> {
    if text.len() > limit.div_ceil(3) * 4 {
        return Err(Error::Bounds);
    }
    let bytes = STANDARD.decode(text).map_err(vault::Error::Encoding)?;
    if bytes.len() > limit {
        return Err(Error::Bounds);
    }
    Ok(bytes)
}

fn public(text: &str) -> Result<XWingPublicKey> {
    Ok(XWingPublicKey::from_bytes(&decode(
        text,
        vault::XWING_PUBLIC_LEN,
    )?)?)
}

// SyncValue redacts Debug and zeroizes the encoded string on drop.
// Decode directly into a zeroizing buffer even on malformed base64.
fn secret<const N: usize>(text: &SyncValue) -> Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0; N]);
    if STANDARD.decode_slice(text.expose(), &mut bytes[..]) != Ok(N) {
        return Err(vault::Error::Open.into());
    }
    Ok(bytes)
}

fn private(text: &SyncValue) -> Result<XWingSecretKey> {
    let bytes = secret::<{ vault::XWING_SECRET_LEN }>(text)?;
    Ok(XWingSecretKey::from_bytes(&bytes[..])?)
}

pub(super) fn generate() -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Pair {
        public_key_b64: String,
        secret_key_b64: SyncValue,
    }
    let key = XWingSecretKey::generate()?;
    answer(Pair {
        public_key_b64: STANDARD.encode(key.public().to_bytes()),
        secret_key_b64: SyncValue::new(Zeroizing::new(STANDARD.encode(key.to_bytes()))),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Address {
    member_id: String,
    public_key_b64: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seal {
    sender_member_id: String,
    sender_secret_key_b64: SyncValue,
    sequence: u64,
    payload: SyncPayload,
    recipients: Vec<Address>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.contains('\0')
}

impl Seal {
    pub(super) fn seal(self) -> Result<Vec<u8>> {
        #[derive(Serialize)]
        struct Sealed {
            envelope_b64: String,
        }

        let mut seen = BTreeSet::new();
        if self.sequence == 0
            || !valid_id(&self.sender_member_id)
            || !(1..=MAX_SENDERS).contains(&self.recipients.len())
            || self.recipients.iter().any(|r| {
                !valid_id(&r.member_id)
                    || r.member_id == self.sender_member_id
                    || !seen.insert(&r.member_id)
            })
            || self.payload.entries.iter().any(|update| {
                matches!(
                    update.body,
                    vault::UpdateBody::Upsert {
                        sync: vault::SyncMode::LocalOnly,
                        ..
                    }
                )
            })
        {
            return Err(Error::Bounds);
        }
        let keys = self
            .recipients
            .iter()
            .map(|r| public(&r.public_key_b64))
            .collect::<Result<Vec<_>>>()?;
        let recipients: Vec<_> = self
            .recipients
            .iter()
            .zip(&keys)
            .map(|(r, public)| Recipient {
                member_id: &r.member_id,
                public,
            })
            .collect();
        let sender = Sender {
            member_id: &self.sender_member_id,
            secret: &private(&self.sender_secret_key_b64)?,
        };
        let envelope = vault::seal_update(&sender, self.sequence, &recipients, &self.payload)?;
        let bytes = serde_json::to_vec(&envelope)?;
        if bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(Error::Bounds);
        }
        answer(Sealed {
            envelope_b64: STANDARD.encode(bytes),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    recipient_member_id: String,
    secret_key_b64: SyncValue,
    envelope_b64: String,
    sender_member_id: String,
    sender_public_key_b64: String,
    sequence: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Opened {
    sender_member_id: String,
    payload: SyncPayload,
}

impl Open {
    pub(super) fn open(self) -> Result<Vec<u8>> {
        let bytes = decode(&self.envelope_b64, MAX_ENVELOPE_BYTES)?;
        let envelope: Envelope = serde_json::from_slice(&bytes)?;
        if self.sequence == 0
            || envelope.sequence != self.sequence
            || envelope.sender != self.sender_member_id
            || !valid_id(&envelope.sender)
            || !valid_id(&self.recipient_member_id)
        {
            return Err(vault::Error::Open.into());
        }
        let payload = vault::open_update(
            &envelope,
            &self.recipient_member_id,
            &private(&self.secret_key_b64)?,
            &public(&self.sender_public_key_b64)?,
        )?;
        answer(Opened {
            sender_member_id: envelope.sender,
            payload,
        })
    }
}
