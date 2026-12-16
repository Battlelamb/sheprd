//! End-to-end encrypted static session snapshots: built from the host's
//! allowlist projection, sealed under a single-use 32-byte secret, uploaded to
//! a trusted HTTPS relay for a bounded duration, and tracked privately so the
//! owner can still see and delete them early across daemon restarts.
//!
//! Neither the transcript nor the link's decryption secret is ever persisted.
//! Only non-secret metadata and an independent delete token (which can only
//! remove the blob from the relay, never open it) are saved in a private file.

use crate::{
    control::sharing::{ShareCard, ShareHistory, ShareMode, ShareSummary},
    sharing::{Content, Error, Result, ShareId, projection},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use secrecy::{ExposeSecret, SecretBox, SecretString};
use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::{
    Transcript,
    sharing::{
        VERSION,
        admission::VIEWER_PATH,
        snapshot::{MAX_STATIC_SNAPSHOT_BYTES, STATIC_FRAGMENT_PREFIX, StaticSnapshot},
    },
};
use sheprd_client::private_file;
use sheprd_relay::{
    Endpoint,
    wire::{DELETE_TOKEN_LEN, DeleteToken, INVITATION_ID_LEN, InvitationId, static_delete_hash},
};
use sheprd_tunnel::sealed;
use std::{
    collections::BTreeMap,
    fmt,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const FILE_VERSION: u32 = 1;
const MAX_STATE_BYTES: usize = 128 * 1024;
pub(crate) const MAX_STATIC_RECORDS: usize = 64;

/// Why a new [`StaticRecord`] could not be stored on disk.
#[derive(Debug)]
pub(crate) enum InsertError {
    LimitReached,
    Io(std::io::Error),
}

/// A sealed static snapshot ready to upload, with its one-time link secret and
/// owner delete token.
pub(crate) struct Prepared {
    pub(crate) id: InvitationId,
    pub(crate) sealed: Vec<u8>,
    pub(crate) delete_token: DeleteToken,
    pub(crate) delete_hash: [u8; 32],
    secret: SecretBox<[u8; sealed::SECRET_LEN]>,
}

impl Prepared {
    /// Builds the short static link (`https://RELAY/share/[card_id]#s.SECRET`).
    pub(crate) fn link(&self, relay: &Endpoint, card: Option<&InvitationId>) -> SecretString {
        let secret = URL_SAFE_NO_PAD.encode(self.secret.expose_secret());
        let card = card
            .map(|id| URL_SAFE_NO_PAD.encode(id))
            .unwrap_or_default();
        format!("{relay}{VIEWER_PATH}{card}#{STATIC_FRAGMENT_PREFIX}{secret}").into()
    }
}

/// Projects `transcript` through the host's allowlist filter, validates it as a
/// [`StaticSnapshot`], and seals it under a fresh random 32-byte secret.
/// Returns `Ok(None)` if the filtered transcript has no shareable entries.
pub(crate) fn prepare(
    relay: &Endpoint,
    transcript: &Transcript,
    include_tools: bool,
    created_ms: u64,
    expires_ms: u64,
) -> Result<Option<Prepared>> {
    if !relay.is_secure() {
        return Err(Error::InvalidInvitation);
    }
    let projected = projection::static_snapshot(
        transcript,
        Content {
            tools: include_tools,
        },
    )?;
    if projected.entries.is_empty() {
        return Ok(None);
    }
    let snapshot = StaticSnapshot {
        version: VERSION,
        relay: relay.to_string(),
        created_ms,
        expires_ms,
        transcript: Box::new(projected),
    };
    snapshot
        .validate(&relay.to_string())
        .map_err(|_| Error::Limit)?;
    let json = serde_json::to_vec(&snapshot)?;
    if json.len() + sealed::OVERHEAD > MAX_STATIC_SNAPSHOT_BYTES {
        return Err(Error::Limit);
    }
    let (secret, boxed) = sealed::seal(&json)?;
    let id = sealed::id(&secret);
    let secret = SecretBox::new(Box::new(*secret));
    if boxed.len() > MAX_STATIC_SNAPSHOT_BYTES {
        return Err(Error::Limit);
    }
    let mut delete_token = [0u8; DELETE_TOKEN_LEN];
    getrandom::fill(&mut delete_token).map_err(Error::Random)?;
    let delete_hash = static_delete_hash(&delete_token);
    Ok(Some(Prepared {
        id,
        sealed: boxed,
        delete_token,
        delete_hash,
        secret,
    }))
}

/// Uploads an already-sealed static snapshot (and optional approved PNG card)
/// to a connected relay, returning the published card id (if any) and the
/// one-time static link.
pub(crate) async fn upload(
    connection: &quinn::Connection,
    relay: &Endpoint,
    token: &[u8],
    prepared: &Prepared,
    seconds: u32,
    card_png: Option<Vec<u8>>,
    supports_cards: bool,
) -> std::result::Result<(Option<InvitationId>, SecretString), sheprd_relay::client::Error> {
    let drawn = if supports_cards {
        card_png.and_then(|png| {
            let mut id = [0u8; INVITATION_ID_LEN];
            getrandom::fill(&mut id).ok().map(|()| (id, png))
        })
    } else {
        None
    };
    let card_arg = drawn.as_ref().map(|(id, png)| (*id, png.as_slice()));
    sheprd_relay::client::publish_static(
        connection,
        token,
        prepared.id,
        seconds,
        prepared.delete_hash,
        &prepared.sealed,
        card_arg,
    )
    .await?;
    let card_id = drawn.map(|(id, _)| id);
    let link = prepared.link(relay, card_id.as_ref());
    Ok((card_id, link))
}

/// Resolved trusted relay endpoint, certificate pin, and listen token for
/// deleting a previously published static snapshot.
pub(crate) struct DeleteTarget {
    pub(crate) endpoint: Endpoint,
    pub(crate) pin: Option<[u8; 32]>,
    pub(crate) token: Option<crate::control::relays::ListenToken>,
}

/// Validated relay target for deleting a previously published static snapshot.
/// Uses the saved canonical HTTPS relay address even if the owner later removed
/// that relay from Settings, preserving any configured or saved QUIC pin and
/// saved listen token.
pub(crate) fn delete_target(
    relays: Option<&crate::relay::Relays>,
    record: &StaticRecord,
) -> Option<DeleteTarget> {
    let endpoint = Endpoint::parse(&record.relay).ok()?;
    if !endpoint.is_secure() || endpoint.to_string() != record.relay {
        return None;
    }
    let pin = relays.and_then(|r| r.pin(&endpoint)).or(record.pin);
    let token = relays.and_then(|r| r.token_for(&endpoint));
    Some(DeleteTarget {
        endpoint,
        pin,
        token,
    })
}

/// Attempts to delete a previously published static snapshot from its saved
/// relay, even if that relay was later removed from the daemon's configured
/// relay list.
pub(crate) async fn delete_from_relay(
    relays: Option<&crate::relay::Relays>,
    record: &StaticRecord,
) -> std::result::Result<bool, sheprd_relay::client::Error> {
    let Some(target) = delete_target(relays, record) else {
        return Err(sheprd_relay::client::Error::Refused(
            sheprd_relay::wire::Status::Refused,
        ));
    };
    let token_bytes = target
        .token
        .as_ref()
        .map_or(&[][..], |token| token.expose().as_bytes());
    let (connection, _) = sheprd_relay::client::reach_share(&target.endpoint, target.pin).await?;
    let deleted = sheprd_relay::client::delete_static(
        &connection,
        token_bytes,
        record.id,
        &record.delete_token,
    )
    .await;
    connection.close(0u32.into(), b"done");
    deleted
}

/// Non-secret metadata + delete token for one uploaded static snapshot.
/// Never stores the link's decryption secret or transcript content.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StaticRecord {
    pub(crate) share: ShareId,
    pub(crate) pane: String,
    pub(crate) include_tools: bool,
    pub(crate) created_ms: u64,
    pub(crate) expires_ms: u64,
    pub(crate) relay: String,
    /// Optional QUIC certificate pin saved at publish time so early deletion
    /// keeps pin verification even if the relay is later removed from settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pin: Option<[u8; 32]>,
    pub(crate) card: ShareCard,
    pub(crate) id: InvitationId,
    pub(crate) delete_token: DeleteToken,
}

impl fmt::Debug for StaticRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaticRecord")
            .field("share", &self.share)
            .field("pane", &self.pane)
            .field("relay", &self.relay)
            .field("expires_ms", &self.expires_ms)
            .field("delete_token", &"[redacted]")
            .finish()
    }
}

impl StaticRecord {
    pub(crate) fn summary(&self) -> ShareSummary {
        ShareSummary {
            share: self.share.0,
            pane: self.pane.clone(),
            mode: ShareMode::Static,
            history: ShareHistory::All,
            include_tools: self.include_tools,
            created_ms: self.created_ms,
            expires_ms: self.expires_ms,
            grants: 1,
            relay: self.relay.clone(),
            card: self.card,
            viewers: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskState {
    version: u32,
    records: Vec<StaticRecord>,
}

/// Private bounded store of active static snapshots (for listing and early
/// deletion across daemon restarts).
pub(crate) struct StaticStore {
    path: PathBuf,
    records: BTreeMap<ShareId, StaticRecord>,
}

impl StaticStore {
    pub(crate) fn open(directory: &Path, now_ms: u64) -> Self {
        let path = directory.join("static-shares.json");
        let records = load(&path, now_ms);
        Self { path, records }
    }

    pub(crate) fn list(&mut self, now_ms: u64) -> Vec<ShareSummary> {
        let before = self.records.len();
        self.records.retain(|_, record| record.expires_ms > now_ms);
        if self.records.len() != before {
            self.save_best_effort();
        }
        self.records.values().map(StaticRecord::summary).collect()
    }

    pub(crate) fn has_capacity(&mut self, now_ms: u64) -> bool {
        let before = self.records.len();
        self.records.retain(|_, entry| entry.expires_ms > now_ms);
        if self.records.len() != before {
            self.save_best_effort();
        }
        self.records.len() < MAX_STATIC_RECORDS
    }

    pub(crate) fn insert(
        &mut self,
        record: StaticRecord,
        now_ms: u64,
    ) -> std::result::Result<(), InsertError> {
        self.records.retain(|_, entry| entry.expires_ms > now_ms);
        if self.records.len() >= MAX_STATIC_RECORDS && !self.records.contains_key(&record.share) {
            return Err(InsertError::LimitReached);
        }
        let key = record.share;
        let previous = self.records.insert(key, record);
        if let Err(error) = save(&self.path, &self.records) {
            match previous {
                Some(old) => {
                    self.records.insert(key, old);
                }
                None => {
                    self.records.remove(&key);
                }
            }
            return Err(InsertError::Io(error));
        }
        Ok(())
    }

    pub(crate) fn get(&self, share: ShareId) -> Option<StaticRecord> {
        self.records.get(&share).cloned()
    }

    pub(crate) fn remove(&mut self, share: ShareId) -> Option<StaticRecord> {
        let removed = self.records.remove(&share);
        if removed.is_some() {
            self.save_best_effort();
        }
        removed
    }

    /// Returns a cloned snapshot of all tracked records without mutating or
    /// clearing persisted state, so callers can confirm each relay deletion
    /// before removing its record.
    pub(crate) fn snapshot_all(&self) -> Vec<StaticRecord> {
        self.records.values().cloned().collect()
    }

    fn save_best_effort(&self) {
        if let Err(error) = save(&self.path, &self.records) {
            tracing::warn!(%error, "could not save static share metadata");
        }
    }
}

fn load(path: &Path, now_ms: u64) -> BTreeMap<ShareId, StaticRecord> {
    let mut bytes = Vec::new();
    let Ok(file) = File::open(path) else {
        return BTreeMap::new();
    };
    if file
        .take(MAX_STATE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.is_empty()
        || bytes.len() > MAX_STATE_BYTES
    {
        return BTreeMap::new();
    }
    let Ok(state) = serde_json::from_slice::<DiskState>(&bytes) else {
        return BTreeMap::new();
    };
    if state.version != FILE_VERSION {
        return BTreeMap::new();
    }
    state
        .records
        .into_iter()
        .filter(|record| {
            record.expires_ms > now_ms
                && !record.share.0.is_nil()
                && record.id.len() == INVITATION_ID_LEN
                && Endpoint::parse(&record.relay)
                    .is_ok_and(|ep| ep.is_secure() && ep.to_string() == record.relay)
        })
        .take(MAX_STATIC_RECORDS)
        .map(|record| (record.share, record))
        .collect()
}

fn save(path: &Path, records: &BTreeMap<ShareId, StaticRecord>) -> std::io::Result<()> {
    let state = DiskState {
        version: FILE_VERSION,
        records: records.values().cloned().collect(),
    };
    let bytes = serde_json::to_vec(&state).map_err(std::io::Error::other)?;
    if bytes.len() > MAX_STATE_BYTES {
        return Err(std::io::Error::other("static share state exceeded limit"));
    }
    let Some(directory) = path.parent() else {
        return Err(std::io::Error::other("missing state directory"));
    };
    private_file::prepare(path).map_err(std::io::Error::other)?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}
