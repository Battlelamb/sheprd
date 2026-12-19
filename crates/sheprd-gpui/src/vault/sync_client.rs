//! Fleet vault sync on the desktop (`docs/mobile-secret-vault-plan.md`,
//! Syncing between devices): while the vault is unlocked, each saved or
//! deleted entry becomes a version in its tree and goes to every opted-in
//! member the entry routes to, sealed to that member's X-Wing key; and
//! what waits for this computer is pulled, opened, merged, and sealed
//! again under this vault's own key.
//!
//! Everything here blocks (disk, crypto, and the [`SyncTransport`]), so
//! the service runs it on a background worker. A desktop writes only
//! entries scoped to itself alone, which reach phones as proposals they
//! confirm with a tap; anything else it keeps local. Values never reach a
//! log or an error.

mod state;

use super::error::{Error, Result};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString, zeroize::Zeroizing};
use sheprd_credentials::vault::{
    Applied, Entry, EntryUpdate, Envelope, Member, MetadataKey, Recipient, Records, Replica,
    Revocation, Role, Route, Sender, SyncMode, SyncPayload, SyncValue, UpdateBody, VaultKey,
    VaultStore, Version, XWingPublicKey, XWingSecretKey, open_update, open_value, route_update,
    seal_update, seal_value,
};
use sheprd_remote_control::control::vault::sync::{
    MAX_SYNC_ENVELOPES, SyncAck, SyncAckReply, SyncEnvelope, SyncKind, SyncPullQuery,
    SyncPullReply, SyncPush, SyncPushReply,
};
#[cfg(all(test, unix))]
use state::FILE as STATE_FILE;
use state::Logged;
pub(crate) use state::{LastSync, SyncState};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Pull rounds one sync makes at most, `more` or not.
const MAX_PULL_ROUNDS: usize = 16;

/// The daemon's `/api/v2/vault/sync` routes. Blocking.
pub(crate) trait SyncTransport: Send + Sync {
    fn push(&self, push: &SyncPush) -> Result<SyncPushReply>;
    fn pull(&self, query: &SyncPullQuery) -> Result<SyncPullReply>;
    fn ack(&self, ack: &SyncAck) -> Result<SyncAckReply>;
}

/// An opted-in fleet member: its id, role, and published X-Wing key.
#[derive(Clone, Debug)]
pub(crate) struct Peer {
    pub(crate) member: Member,
    pub(crate) public: XWingPublicKey,
}

/// What a pull did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PullReport {
    /// Envelopes opened.
    pub(crate) opened: usize,
    /// Entry versions and revocations merged.
    pub(crate) applied: usize,
    /// Held for a tap (on a phone).
    pub(crate) staged: usize,
    /// Dropped: unknown sender, a bad seal, or an update the rules refuse.
    pub(crate) rejected: usize,
    /// A received entry whose name another local entry already has.
    pub(crate) conflicts: Vec<String>,
}

/// What a whole sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncReport {
    pub(crate) pushed: usize,
    pub(crate) pull: PullReport,
}

/// What Settings shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SyncStatus {
    pub(crate) peers: usize,
    pub(crate) pending: usize,
    pub(crate) proposals: usize,
    pub(crate) resync_required: bool,
    pub(crate) last: Option<LastSync>,
}

/// What became of a local change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recorded {
    /// Sealed for this many members, waiting to be posted.
    Queued(usize),
    /// Kept on this computer only: a desktop syncs only entries scoped to
    /// itself alone, and a local-only entry never syncs.
    LocalOnly,
}

/// One member's sync session, opened with the vault key.
pub(crate) struct SyncClient {
    store: Arc<VaultStore>,
    key: VaultKey,
    metadata: MetadataKey,
    secret: XWingSecretKey,
    me: Member,
    state: SyncState,
    replica: Replica,
}

impl SyncClient {
    /// Opens the session for `me`, rebuilding the version trees from the
    /// saved state. A state written for another member id starts afresh.
    pub(crate) fn open(
        store: Arc<VaultStore>,
        key: VaultKey,
        metadata: MetadataKey,
        me: Member,
    ) -> Result<Self> {
        let secret = store.ensure_recipient(&key)?;
        let state = SyncState::load(store.dir(), &metadata)?
            .filter(|state| state.me == me.id)
            .unwrap_or_else(|| SyncState::new(&me.id));
        let mut client = Self {
            store,
            key,
            metadata,
            secret,
            replica: Replica::new(me.clone()),
            me,
            state,
        };
        client.replay()?;
        Ok(client)
    }

    fn replay(&mut self) -> Result<()> {
        for logged in &self.state.log {
            match logged {
                Logged::Update { from, role, update } => {
                    let update = state::open_logged(update, &self.key)?;
                    let from = Member {
                        id: from.clone(),
                        role: (*role).into(),
                    };
                    // Refusals were refused when first applied too.
                    let _ = self.replica.apply(&from, update);
                }
                Logged::Checkpoint { update } => {
                    let update = state::open_logged(update, &self.key)?;
                    self.replica.restore_checkpoint(update);
                }
                Logged::Waiting { from, role, update } => {
                    let update = state::open_logged(update, &self.key)?;
                    let from = Member {
                        id: from.clone(),
                        role: (*role).into(),
                    };
                    self.replica.restore_waiting(&from, update);
                }
                Logged::Revocation { revocation, .. } => {
                    self.replica.restore_revocation(revocation.clone());
                }
            }
        }
        Ok(())
    }

    fn bound_state(&mut self) -> Result<()> {
        self.state.compact(&self.replica, &self.key, state::MAX_LOG)
    }

    #[cfg(test)]
    pub(crate) fn compact_for_test(&mut self, max_log: usize) -> Result<()> {
        self.state.compact(&self.replica, &self.key, max_log)
    }

    /// This computer's X-Wing public key, as the fleet publishes it.
    #[cfg(test)]
    pub(crate) fn public(&self) -> XWingPublicKey {
        self.secret.public()
    }

    #[cfg(test)]
    pub(crate) fn replica(&self) -> &Replica {
        &self.replica
    }

    pub(crate) fn status(&self, peers: usize) -> SyncStatus {
        SyncStatus {
            peers,
            pending: self.state.outbound.len(),
            proposals: self.replica.proposals().len(),
            resync_required: self.state.resync_required,
            last: self.state.last.clone(),
        }
    }

    /// The winning version of `entry_id`, the parent of the next change.
    fn head(&self, entry_id: &str) -> Option<&EntryUpdate> {
        self.replica.tree(entry_id)?.winner()
    }

    /// Records `entry` (as saved, its value sealed under the vault key) as
    /// a new version and seals it for every peer it routes to.
    pub(crate) fn record_upsert(
        &mut self,
        entry: &Entry,
        peers: &[Peer],
        now: u64,
    ) -> Result<Recorded> {
        if entry.sync == SyncMode::LocalOnly
            || (self.me.role != Role::Phone && !entry.scope.is_only(&self.me.id))
        {
            return Ok(Recorded::LocalOnly);
        }
        let value = open_value(&self.key, &entry.id, &entry.name, &entry.sealed)?;
        let body = UpdateBody::Upsert {
            name: entry.name.clone(),
            label: entry.label.clone(),
            note: entry.note.clone(),
            scope: entry.scope.clone(),
            default_destination: entry.default_destination.clone(),
            origin: entry.origin.clone(),
            sync: entry.sync.clone(),
            value: SyncValue::new(Zeroizing::new(value.expose_secret().to_owned())),
        };
        self.record(&entry.id, body, peers, now)
    }

    /// Records the deletion of `entry` as a tombstone on its head. An
    /// entry that never synced has nothing to tell anyone.
    pub(crate) fn record_delete(
        &mut self,
        entry: &Entry,
        peers: &[Peer],
        now: u64,
    ) -> Result<Recorded> {
        if self.head(&entry.id).is_none()
            || (self.me.role != Role::Phone && !entry.scope.is_only(&self.me.id))
        {
            return Ok(Recorded::LocalOnly);
        }
        self.record(&entry.id, UpdateBody::Tombstone { at: now }, peers, now)
    }

    fn record(
        &mut self,
        entry_id: &str,
        body: UpdateBody,
        peers: &[Peer],
        now: u64,
    ) -> Result<Recorded> {
        let head = self.head(entry_id);
        let parent = head.map(|update| update.version.clone());
        let previous = head.and_then(|update| update.body.scope()).cloned();
        let update = EntryUpdate {
            entry_id: entry_id.to_owned(),
            version: Version {
                counter: parent.as_ref().map_or(1, |parent| parent.counter + 1),
                member: self.me.id.clone(),
            },
            parent,
            body,
        };
        let me = self.me.clone();
        self.replica
            .apply(&me, update.clone())
            .map_err(|_| Error::SyncState)?;
        self.state
            .log
            .push(Logged::update(&me.id, me.role, &update, &self.key)?);
        let mut queued = 0;
        for peer in peers.iter().filter(|peer| peer.member.id != me.id) {
            let payload = match route_update(&update, previous.as_ref(), &peer.member) {
                Route::Send => SyncPayload {
                    entries: vec![update.clone()],
                    ..SyncPayload::default()
                },
                Route::Revoke => SyncPayload {
                    revocations: vec![Revocation {
                        entry_id: entry_id.to_owned(),
                        version: update.version.clone(),
                        at: now,
                    }],
                    ..SyncPayload::default()
                },
                Route::Skip => continue,
            };
            self.enqueue(peer, SyncKind::Entry, &payload, now)?;
            queued += 1;
        }
        self.bound_state()?;
        Ok(Recorded::Queued(queued))
    }

    /// Seals `payload` for `peer` with its next sequence number.
    fn enqueue(
        &mut self,
        peer: &Peer,
        kind: SyncKind,
        payload: &SyncPayload,
        now: u64,
    ) -> Result<()> {
        let seq = self
            .state
            .sent_seq
            .get(&peer.member.id)
            .copied()
            .unwrap_or(0)
            + 1;
        let sealed = seal_update(
            &Sender {
                member_id: &self.me.id,
                secret: &self.secret,
            },
            seq,
            &[Recipient {
                member_id: &peer.member.id,
                public: &peer.public,
            }],
            payload,
        )?;
        let json = serde_json::to_vec(&sealed).map_err(|_| Error::SyncState)?;
        let envelope = SyncEnvelope {
            id: uuid::Uuid::new_v4().simple().to_string(),
            sender_member_id: self.me.id.clone(),
            recipient_member_id: peer.member.id.clone(),
            seq,
            created_secs: now,
            kind,
            ciphertext_b64: STANDARD.encode(json),
        };
        envelope.check().map_err(|_| Error::SyncState)?;
        self.state.sent_seq.insert(peer.member.id.clone(), seq);
        self.state.outbound.push(envelope);
        Ok(())
    }

    /// Posts what waits, a push at a time; what a push carried is done
    /// whatever the daemon kept, since it counts and drops what it will
    /// not hold. The rest waits for the next sync on failure.
    pub(crate) fn flush(&mut self, transport: &dyn SyncTransport) -> Result<usize> {
        let mut pushed = 0;
        while !self.state.outbound.is_empty() {
            let take = self.state.outbound.len().min(MAX_SYNC_ENVELOPES);
            let push = SyncPush {
                envelopes: self.state.outbound[..take].to_vec(),
            };
            transport.push(&push)?;
            self.state.outbound.drain(..take);
            pushed += take;
        }
        Ok(pushed)
    }

    /// Pulls, opens, merges, stores, and acknowledges what waits, a batch
    /// at a time. Each batch reaches disk before the daemon hears of it:
    /// first the records, then the sync state, and only then the ack. A
    /// failed write leaves the batch unacknowledged on the daemon and this
    /// session as it was before the batch, so the next pull takes it again.
    pub(crate) fn pull(
        &mut self,
        transport: &dyn SyncTransport,
        peers: &[Peer],
        now: u64,
    ) -> Result<PullReport> {
        let mut report = PullReport::default();
        for _ in 0..MAX_PULL_ROUNDS {
            let reply = transport.pull(&SyncPullQuery {
                recipient: self.me.id.clone(),
                after_seq: self.state.applied_seq.clone(),
            })?;
            let checkpoint = self.state.clone();
            if reply.resync_required && !self.state.resync_required {
                self.state.resync_required = true;
                self.state.resync_requested = false;
            }
            let mut batch = PullReport::default();
            let mut changed = BTreeSet::new();
            let mut senders = BTreeSet::new();
            for envelope in &reply.envelopes {
                if self.receive(envelope, peers, &mut batch, &mut changed) {
                    senders.insert(envelope.sender_member_id.clone());
                }
            }
            let persisted = self.persist_batch(&changed, &checkpoint, now);
            let conflicts = match persisted {
                Ok(conflicts) => conflicts,
                Err(error) => {
                    self.restore(checkpoint)?;
                    return Err(error);
                }
            };
            report.opened += batch.opened;
            report.applied += batch.applied;
            report.staged += batch.staged;
            report.rejected += batch.rejected;
            for name in conflicts {
                if !report.conflicts.contains(&name) {
                    report.conflicts.push(name);
                }
            }
            if !senders.is_empty() {
                let through_seq: BTreeMap<String, u64> = self
                    .state
                    .applied_seq
                    .iter()
                    .filter(|(sender, _)| senders.contains(*sender))
                    .map(|(sender, seq)| (sender.clone(), *seq))
                    .collect();
                // Only now, with both files on disk.
                transport.ack(&SyncAck {
                    recipient: self.me.id.clone(),
                    through_seq,
                })?;
            }
            if !reply.more || reply.envelopes.is_empty() {
                break;
            }
        }
        if self.state.resync_required && !self.state.resync_requested {
            self.request_resync(peers, now)?;
        }
        self.bound_state()?;
        Ok(report)
    }

    /// Writes a pulled batch: the records first, then the sync state when
    /// it moved past `checkpoint`. Returns the names a local entry already
    /// has.
    fn persist_batch(
        &mut self,
        changed: &BTreeSet<String>,
        checkpoint: &SyncState,
        now: u64,
    ) -> Result<Vec<String>> {
        let conflicts = self.materialize(changed, now)?;
        if self.state != *checkpoint {
            self.bound_state()?;
            self.save()?;
        }
        Ok(conflicts)
    }

    /// Puts the session back to `state`, as saved before a batch whose
    /// writes failed: the trees are rebuilt from its log.
    fn restore(&mut self, state: SyncState) -> Result<()> {
        self.state = state;
        self.replica = Replica::new(self.me.clone());
        self.replay()
    }

    /// Takes one envelope; whether it advanced its sender's sequence.
    fn receive(
        &mut self,
        envelope: &SyncEnvelope,
        peers: &[Peer],
        report: &mut PullReport,
        changed: &mut BTreeSet<String>,
    ) -> bool {
        let sender = &envelope.sender_member_id;
        let Some(peer) = peers.iter().find(|peer| peer.member.id == *sender) else {
            // A member the fleet no longer lists: dropped unopened.
            report.rejected += 1;
            return false;
        };
        let last = self.state.applied_seq.get(sender).copied().unwrap_or(0);
        if envelope.recipient_member_id != self.me.id || envelope.seq <= last {
            return false;
        }
        if envelope.seq != last + 1 {
            // Something before it is gone: merge what came, ask for a
            // snapshot for what did not.
            self.state.resync_required = true;
        }
        self.state.applied_seq.insert(sender.clone(), envelope.seq);
        let Some(payload) = self.open_envelope(envelope, peer) else {
            report.rejected += 1;
            return true;
        };
        report.opened += 1;
        match envelope.kind {
            SyncKind::Entry | SyncKind::Snapshot | SyncKind::Delivery => {
                self.merge(&peer.member, payload, report, changed);
                if envelope.kind == SyncKind::Snapshot {
                    self.state.resync_required = false;
                    self.state.resync_requested = false;
                }
            }
            // A desktop holds only its own entries: snapshots come from
            // phones.
            SyncKind::ResyncRequest => {}
        }
        true
    }

    fn open_envelope(&self, envelope: &SyncEnvelope, peer: &Peer) -> Option<SyncPayload> {
        let bytes = STANDARD.decode(&envelope.ciphertext_b64).ok()?;
        let sealed: Envelope = serde_json::from_slice(&bytes).ok()?;
        // The daemon's header is unauthenticated: it must match the seal.
        if sealed.sender != envelope.sender_member_id || sealed.sequence != envelope.seq {
            return None;
        }
        open_update(&sealed, &self.me.id, &self.secret, &peer.public).ok()
    }

    fn merge(
        &mut self,
        from: &Member,
        payload: SyncPayload,
        report: &mut PullReport,
        changed: &mut BTreeSet<String>,
    ) {
        for update in payload.entries {
            let logged = Logged::update(&from.id, from.role, &update, &self.key);
            let entry_id = update.entry_id.clone();
            match self.replica.apply(from, update) {
                Ok(Applied::Applied | Applied::Waiting) => {
                    report.applied += 1;
                    changed.insert(entry_id);
                }
                Ok(Applied::Staged) => report.staged += 1,
                Ok(Applied::Duplicate | Applied::Revoked) => continue,
                Err(_) => {
                    report.rejected += 1;
                    continue;
                }
            }
            match logged {
                Ok(logged) => self.state.log.push(logged),
                Err(_) => report.rejected += 1,
            }
        }
        for revocation in payload.revocations {
            let entry_id = revocation.entry_id.clone();
            // `Replica::revoke` checks this too; a revocation that is not
            // a phone's own never reaches the replica or the log.
            let own_phone = from.role == Role::Phone && revocation.version.member == from.id;
            if own_phone && self.replica.revoke(from, revocation.clone()).is_ok() {
                report.applied += 1;
                changed.insert(entry_id);
                self.state.log.push(Logged::Revocation {
                    from: from.id.clone(),
                    role: from.role.into(),
                    revocation,
                });
            } else {
                report.rejected += 1;
            }
        }
    }

    /// Writes each changed entry's winner into the store, sealed under
    /// this vault's key; a tombstone or revocation removes it. Returns
    /// the names a local entry already has.
    fn materialize(&self, changed: &BTreeSet<String>, now: u64) -> Result<Vec<String>> {
        if changed.is_empty() {
            return Ok(Vec::new());
        }
        let mut records = self.store.load()?;
        let mut conflicts = Vec::new();
        for entry_id in changed {
            match self.head(entry_id).map(|update| &update.body) {
                Some(UpdateBody::Upsert {
                    name,
                    label,
                    note,
                    scope,
                    default_destination,
                    origin,
                    sync,
                    value,
                }) => {
                    if records
                        .entries
                        .iter()
                        .any(|entry| entry.name == *name && entry.id != *entry_id)
                    {
                        conflicts.push(name.clone());
                        continue;
                    }
                    let value = SecretString::from(value.expose().to_owned());
                    let sealed = seal_value(&self.key, entry_id, name, &value)?;
                    upsert(
                        &mut records,
                        Entry {
                            id: entry_id.clone(),
                            name: name.clone(),
                            label: label.clone(),
                            note: note.clone(),
                            scope: scope.clone(),
                            default_destination: default_destination.clone(),
                            created: now,
                            updated: now,
                            sealed,
                            origin: origin.clone(),
                            sync: sync.clone(),
                            deliveries: Vec::new(),
                        },
                    );
                }
                Some(UpdateBody::Tombstone { .. }) | None => {
                    records.entries.retain(|entry| entry.id != *entry_id);
                }
            }
        }
        self.store.save(&records)?;
        Ok(conflicts)
    }

    /// Asks the members that hold what this computer is entitled to for a
    /// snapshot: phones, which hold every entry.
    fn request_resync(&mut self, peers: &[Peer], now: u64) -> Result<()> {
        let phones: Vec<&Peer> = peers
            .iter()
            .filter(|peer| peer.member.role == Role::Phone && peer.member.id != self.me.id)
            .collect();
        for phone in phones {
            self.enqueue(phone, SyncKind::ResyncRequest, &SyncPayload::default(), now)?;
        }
        self.state.resync_requested = true;
        Ok(())
    }

    /// Pushes, pulls, pushes what the pull queued, and saves; the outcome
    /// is saved either way, for Settings.
    pub(crate) fn sync(
        &mut self,
        transport: &dyn SyncTransport,
        peers: &[Peer],
        now: u64,
    ) -> Result<SyncReport> {
        let result = (|| {
            let mut pushed = self.flush(transport)?;
            let pull = self.pull(transport, peers, now)?;
            pushed += self.flush(transport)?;
            Ok(SyncReport { pushed, pull })
        })();
        self.replica.prune(now);
        self.state.last = Some(match &result {
            Ok(report) => LastSync {
                at_secs: now,
                ok: true,
                pushed: report.pushed,
                pulled: report.pull.opened,
            },
            Err(_) => LastSync {
                at_secs: now,
                ok: false,
                ..LastSync::default()
            },
        });
        self.save()?;
        result
    }

    /// Writes the state file. Blocking.
    pub(crate) fn save(&self) -> Result<()> {
        self.state.save(self.store.dir(), &self.metadata)
    }

    #[cfg(test)]
    pub(crate) fn state(&self) -> &SyncState {
        &self.state
    }
}

/// Replaces the entry with `entry.id`, keeping its created time and
/// delivery records, or adds it.
fn upsert(records: &mut Records, entry: Entry) {
    match records.entries.iter_mut().find(|held| held.id == entry.id) {
        Some(held) => {
            let created = held.created;
            let deliveries = std::mem::take(&mut held.deliveries);
            *held = Entry {
                created,
                deliveries,
                ..entry
            };
        }
        None => records.entries.push(entry),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
