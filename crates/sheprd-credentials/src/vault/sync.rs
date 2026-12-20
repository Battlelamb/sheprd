//! Sync updates between fleet members (`sheprd.vault.sync.v1`). A fresh
//! content key seals the payload in 64 KiB segments with
//! `XChaCha20-Poly1305` STREAM (a 19-byte random prefix, a 32-bit segment
//! counter, and a last-segment flag as the nonce), so large snapshots
//! stream. The content key is wrapped once per recipient under a key
//! derived from an X-Wing encapsulation to that recipient and a static
//! X25519 agreement with the sender, as HPKE's auth mode, so each
//! recipient knows which member wrote it. Values travel opened inside the
//! seal and are sealed again under the receiver's own vault key.

use super::{
    Error, Result,
    model::{CredentialOrigin, DeliveryRecord, Scope, SyncMode},
    xwing::{XWingPublicKey, XWingSecretKey, derive},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chacha20poly1305::{
    KeyInit as _, XChaCha20Poly1305,
    aead::{Aead as _, Payload},
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use zeroize::Zeroizing;

/// Names a sync update in every derivation and associated data.
pub const SYNC_INFO: &[u8] = b"sheprd.vault.sync.v1";
/// A plaintext segment's length.
pub const SEGMENT_LEN: usize = 64 * 1024;
/// How long a deletion is remembered: longer than any outbox keeps an
/// update, so a returning copy cannot bring a deleted entry back.
pub const TOMBSTONE_TTL_SECS: u64 = 365 * 24 * 60 * 60;
/// How long a daemon's outbox keeps an update for an absent recipient.
pub const OUTBOX_TTL_SECS: u64 = 30 * 24 * 60 * 60;
const TAG_LEN: usize = 16;
const PREFIX_LEN: usize = 19;
/// The most recipients one update is wrapped for.
const MAX_RECIPIENTS: usize = 64;

/// An entry version: a counter exactly one more than its parent's, and the
/// member that wrote it. Ordered by counter, then member id.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Version {
    pub counter: u64,
    pub member: String,
}

/// A value carried opened inside an update's seal: zeroized on drop and
/// never shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncValue(Zeroizing<String>);

impl SyncValue {
    #[must_use]
    pub fn new(value: Zeroizing<String>) -> Self {
        Self(value)
    }

    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SyncValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncValue([REDACTED])")
    }
}

impl Serialize for SyncValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SyncValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(deserializer).map(|value| Self(Zeroizing::new(value)))
    }
}

/// What an entry update sets.
#[expect(
    clippy::large_enum_variant,
    reason = "updates are few and short-lived; boxing would only add an allocation"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateBody {
    Upsert {
        name: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        note: String,
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_destination: Option<String>,
        #[serde(default)]
        origin: CredentialOrigin,
        #[serde(default)]
        sync: SyncMode,
        value: SyncValue,
    },
    /// The entry was deleted at `at` (Unix seconds).
    Tombstone { at: u64 },
}

impl UpdateBody {
    // Check again at the wire boundary even for updates constructed by
    // hand, without going through the capture queue.
    pub(super) fn valid_lease(&self) -> bool {
        match self {
            Self::Upsert {
                sync: SyncMode::BrokeredLease { refresh_owner },
                value,
                ..
            } => {
                !refresh_owner.trim().is_empty()
                    && value.expose() == super::auto_capture::LEASE_MARKER
            }
            _ => true,
        }
    }

    /// The scope an upsert sets; `None` for a tombstone.
    #[must_use]
    pub fn scope(&self) -> Option<&Scope> {
        match self {
            Self::Upsert { scope, .. } => Some(scope),
            Self::Tombstone { .. } => None,
        }
    }
}

/// One step in an entry's version tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryUpdate {
    pub entry_id: String,
    pub version: Version,
    #[serde(default)]
    pub parent: Option<Version>,
    pub body: UpdateBody,
}

/// Tells a computer an entry's scope no longer covers it: it deletes its
/// copy, and ignores versions of that entry up to `version`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocation {
    pub entry_id: String,
    pub version: Version,
    pub at: u64,
}

/// What an update's seal holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncPayload {
    #[serde(default)]
    pub entries: Vec<EntryUpdate>,
    #[serde(default)]
    pub revocations: Vec<Revocation>,
    #[serde(default)]
    pub deliveries: Vec<DeliveryRecord>,
}

impl SyncPayload {
    fn validate_leases(&self) -> Result<()> {
        if self.entries.iter().any(|entry| !entry.body.valid_lease()) {
            return Err(Error::LeaseValueNotAllowed);
        }
        Ok(())
    }
}

/// The member writing an update.
pub struct Sender<'a> {
    pub member_id: &'a str,
    pub secret: &'a XWingSecretKey,
}

/// A member an update is sealed for.
pub struct Recipient<'a> {
    pub member_id: &'a str,
    pub public: &'a XWingPublicKey,
}

/// The content key, wrapped for one recipient.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrappedRecipient {
    pub member_id: String,
    /// Standard base64 of the X-Wing ciphertext.
    pub kem: String,
    /// Standard base64 of `nonce || XChaCha20-Poly1305(content key)`.
    pub key: String,
}

/// A sealed update as daemons carry it: they see sender, sequence,
/// recipients, and size; never names or values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u32,
    pub sender: String,
    pub sequence: u64,
    pub recipients: Vec<WrappedRecipient>,
    /// Standard base64 of the 19-byte STREAM nonce prefix.
    pub prefix: String,
    /// Standard base64 of the sealed segments, back to back.
    pub payload: String,
}

/// Seals `payload` from `sender` for every recipient.
pub fn seal_update(
    sender: &Sender<'_>,
    sequence: u64,
    recipients: &[Recipient<'_>],
    payload: &SyncPayload,
) -> Result<Envelope> {
    if recipients.is_empty() || recipients.len() > MAX_RECIPIENTS {
        return Err(Error::Seal);
    }
    payload.validate_leases()?;
    let plain = Zeroizing::new(serde_json::to_vec(payload).map_err(Error::Format)?);
    let mut content = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *content).map_err(Error::Random)?;
    let sender_public = sender.secret.public();
    let mut wrapped = Vec::with_capacity(recipients.len());
    for recipient in recipients {
        let (kem, shared) = recipient.public.encapsulate()?;
        let auth = sender.secret.agree(recipient.public)?;
        let ikm = Zeroizing::new([&shared[..], &auth[..]].concat());
        let info = wrap_info(
            sender.member_id,
            &sender_public,
            recipient.member_id,
            recipient.public,
        );
        let wrap = derive(&kem, &ikm, &info)?;
        let mut nonce = [0; 24];
        getrandom::fill(&mut nonce).map_err(Error::Random)?;
        let sealed = cipher(&wrap)?
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: &content[..],
                    aad: &info,
                },
            )
            .map_err(|_| Error::Seal)?;
        wrapped.push(WrappedRecipient {
            member_id: recipient.member_id.to_owned(),
            kem: STANDARD.encode(kem),
            key: STANDARD.encode([&nonce[..], &sealed[..]].concat()),
        });
    }
    let mut prefix = [0; PREFIX_LEN];
    getrandom::fill(&mut prefix).map_err(Error::Random)?;
    let mut envelope = Envelope {
        version: 1,
        sender: sender.member_id.to_owned(),
        sequence,
        recipients: wrapped,
        prefix: STANDARD.encode(prefix),
        payload: String::new(),
    };
    let aad = header_aad(&envelope);
    let body = stream(&content, &prefix, &aad, &plain, true)?;
    envelope.payload = STANDARD.encode(body);
    Ok(envelope)
}

/// Opens an update for the member `me_id`, checking it came from the
/// member whose recipient key is `sender_public`.
pub fn open_update(
    envelope: &Envelope,
    me_id: &str,
    me: &XWingSecretKey,
    sender_public: &XWingPublicKey,
) -> Result<SyncPayload> {
    if envelope.version != 1 {
        return Err(Error::UnsupportedVersion {
            version: envelope.version,
        });
    }
    if envelope.recipients.len() > MAX_RECIPIENTS {
        return Err(Error::Open);
    }
    let mine = envelope
        .recipients
        .iter()
        .find(|r| r.member_id == me_id)
        .ok_or(Error::NotRecipient)?;
    let kem = STANDARD.decode(&mine.kem).map_err(Error::Encoding)?;
    let wrapped = STANDARD.decode(&mine.key).map_err(Error::Encoding)?;
    let shared = me.decapsulate(&kem)?;
    let auth = me.agree(sender_public)?;
    let ikm = Zeroizing::new([&shared[..], &auth[..]].concat());
    let info = wrap_info(&envelope.sender, sender_public, me_id, &me.public());
    let wrap = derive(&kem, &ikm, &info)?;
    let (nonce, sealed) = wrapped.split_at_checked(24).ok_or(Error::Open)?;
    let nonce: &[u8; 24] = nonce.try_into().map_err(|_| Error::Open)?;
    let content = Zeroizing::new(
        cipher(&wrap)?
            .decrypt(
                nonce.into(),
                Payload {
                    msg: sealed,
                    aad: &info,
                },
            )
            .map_err(|_| Error::Open)?,
    );
    let content: &[u8; 32] = content.as_slice().try_into().map_err(|_| Error::Open)?;
    let prefix = STANDARD.decode(&envelope.prefix).map_err(Error::Encoding)?;
    let prefix: [u8; PREFIX_LEN] = prefix.as_slice().try_into().map_err(|_| Error::Open)?;
    let body = STANDARD
        .decode(&envelope.payload)
        .map_err(Error::Encoding)?;
    let plain = stream(content, &prefix, &header_aad(envelope), &body, false)?;
    let payload: SyncPayload = serde_json::from_slice(&plain).map_err(Error::Format)?;
    payload.validate_leases()?;
    Ok(payload)
}

fn cipher(key: &[u8; 32]) -> Result<XChaCha20Poly1305> {
    XChaCha20Poly1305::new_from_slice(key).map_err(|_| Error::Seal)
}

fn wrap_info(
    sender: &str,
    sender_public: &XWingPublicKey,
    recipient: &str,
    public: &XWingPublicKey,
) -> Vec<u8> {
    let mut info = SYNC_INFO.to_vec();
    for part in [
        b"\0wrap\0".as_slice(),
        sender.as_bytes(),
        b"\0",
        recipient.as_bytes(),
        b"\0",
    ] {
        info.extend_from_slice(part);
    }
    info.extend_from_slice(&sender_public.to_bytes());
    info.extend_from_slice(&public.to_bytes());
    info
}

/// Binds the payload to its sender, sequence, and recipient list, so a
/// daemon cannot replay it under another sequence or strip a recipient.
fn header_aad(envelope: &Envelope) -> Vec<u8> {
    let mut aad = SYNC_INFO.to_vec();
    aad.push(0);
    aad.extend_from_slice(envelope.sender.as_bytes());
    aad.push(0);
    aad.extend_from_slice(&envelope.sequence.to_be_bytes());
    for recipient in &envelope.recipients {
        aad.push(0);
        aad.extend_from_slice(recipient.member_id.as_bytes());
    }
    aad
}

/// STREAM over `input`: seals plaintext when `seal`, else opens segments.
fn stream(
    key: &[u8; 32],
    prefix: &[u8; PREFIX_LEN],
    aad: &[u8],
    input: &[u8],
    seal: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    let cipher = cipher(key)?;
    let chunk = if seal {
        SEGMENT_LEN
    } else {
        SEGMENT_LEN + TAG_LEN
    };
    if !seal && input.len() < TAG_LEN {
        return Err(Error::Open);
    }
    let count = input.len().div_ceil(chunk).max(1);
    let mut out = Zeroizing::new(Vec::with_capacity(input.len() + count * TAG_LEN));
    for index in 0..count {
        let start = index * chunk;
        let segment = &input[start..input.len().min(start + chunk)];
        let counter = u32::try_from(index).map_err(|_| Error::Seal)?;
        let mut nonce = [0; 24];
        nonce[..PREFIX_LEN].copy_from_slice(prefix);
        nonce[PREFIX_LEN..PREFIX_LEN + 4].copy_from_slice(&counter.to_be_bytes());
        nonce[23] = u8::from(index + 1 == count);
        let payload = Payload { msg: segment, aad };
        let piece = if seal {
            cipher
                .encrypt((&nonce).into(), payload)
                .map_err(|_| Error::Seal)?
        } else {
            cipher
                .decrypt((&nonce).into(), payload)
                .map_err(|_| Error::Open)?
        };
        out.extend_from_slice(&Zeroizing::new(piece));
    }
    Ok(out)
}
