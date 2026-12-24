//! This daemon's part in the fleet (`docs/relay-plan.md`, Fleet): its own
//! fleet key, its copy of the signed log (`control::fleet`), and what the
//! log grants it and asks of it.
//!
//! - [`store`]: the key and the log on disk, private to this user.
//! - [`me`]: this computer's member bundle and its own host record.
//! - [`ask`]: what Sheprd asks over the control socket.
//! - [`grants`]: what the log makes of this computer: the members' SSH
//!   lines, their keys on the relays, and records for the hosts it may
//!   reach.
//! - [`removals`]: removals passed between daemons inside the relay
//!   tunnel, so they land while every Sheprd window is shut.
//! - [`joins`]: phones asking to join through this computer, waiting for a
//!   person to admit them in Sheprd.
//! - [`bluetooth`]: computers joining, or inviting this one, as they pair
//!   over Bluetooth.
//! - [`links`]: phones on this computer's API through the `Link`s they
//!   signed.
//! - [`scrub`]: forgetting the fleet, with every way it let someone in.
//!
//! Every change bumps [`Fleet::changed`]; `follow` then rewrites what the
//! log grants, off the control thread.

pub(crate) mod ask;
pub(crate) mod bluetooth;
mod checkpoint;
mod cli;
mod error;
mod full;
pub(crate) mod grants;
mod joining;
pub(crate) mod joins;
mod leaving;
pub(crate) mod links;
mod lock;
mod me;
mod plain;
pub(crate) mod removals;
pub(crate) mod scrub;
mod split;
pub(crate) mod spread;
mod store;
mod store_retained;
pub(crate) mod suspensions;

pub(crate) use checkpoint::RetainedRemoval;
#[cfg(all(test, unix))]
use cli::{loopback_client_port, scrub_with};
pub use cli::{run_admit, run_apply, run_ask, run_checkpoint, run_scrub};
pub use error::{Error, Result};

use crate::control::fleet::{
    Body, FleetId, HostId, Inserted, Log, MemberId, Op, OpId, Unsigned, sync,
};
use p256::ecdsa::SigningKey;
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::watch;

/// Tunnel keys remembered per member. A member that proves more has the
/// pairing with each further key revoked at once rather than remembered.
pub(crate) const MAX_PROVEN: usize = 8;

/// How long a removal whose history never arrives keeps its targets cut
/// off: any member that syncs brings the history long before, so only a
/// removal whose history does not exist outlives it.
pub(crate) const UNCONFIRMED_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Removals remembered as held by one peer; past it, some are sent again.
pub(crate) const MAX_HELD_PER_PEER: usize = 2048;

/// A suspension waiting for its removal's history.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Unconfirmed {
    pub(crate) signer: MemberId,
    pub(crate) targets: Vec<MemberId>,
    pub(crate) since_ms: u64,
    /// The removal itself, put to the log again once its history is
    /// held: the log refusing it ends the suspension. Kept for at most
    /// [`MAX_KEPT_REMOVALS`] suspensions, newest first; one without it
    /// lasts until a settled history, its signer, or the TTL ends it.
    pub(crate) op: Option<Op>,
}

/// Suspensions that keep their removal to check again.
pub(crate) const MAX_KEPT_REMOVALS: usize = crate::control::fleet::MAX_PENDING;

/// How long the SSH session that asked for a scrub keeps running after
/// it, to read the answer.
pub(crate) const SCRUB_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// The suspensions held, as `peers.json` keeps them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Suspensions {
    pub(crate) unconfirmed: BTreeMap<OpId, Unconfirmed>,
    pub(crate) folded: suspensions::FoldedMap,
}

impl Suspensions {
    fn of(inner: &Inner) -> Self {
        Self {
            unconfirmed: inner.unconfirmed.clone(),
            folded: inner.folded.clone(),
        }
    }
}

/// The daemon's fleet: its key, and its log once it founded or joined one.
#[derive(Debug)]
pub(crate) struct Fleet {
    state_dir: PathBuf,
    key: SigningKey,
    me: MemberId,
    /// This computer as a host, from its certificate authority's
    /// certificate: a computer that is not a member holds the log as a host
    /// the fleet shares, and lets in the members allowed there.
    host: Option<HostId>,
    /// This computer joined its fleet as a shared host, not as a member
    /// (`fleet/hosted` names that fleet): only then does it act as `host`
    /// without being a member. A member that was removed never does.
    hosted: AtomicBool,
    inner: Mutex<Inner>,
    changed: watch::Sender<u64>,
    /// Held while what the log grants is read and written, and while a
    /// scrub forgets it, so a write of the old fleet never lands after a
    /// scrub took its access away.
    writing: Mutex<()>,
    /// When this computer last forgot its fleet (`fleet scrub`), and the
    /// SSH session that asked for it, by its client port on loopback: only
    /// that session keeps [`SCRUB_GRACE`] to read the answer.
    scrubbed: Mutex<Option<(std::time::Instant, u16)>>,
    /// Removal exchanges other members dialed in for, at most
    /// `removals::CONCURRENT` at once.
    pub(crate) inbound: tokio::sync::Semaphore,
    /// The log synced with other members over the tunnel (`spread`).
    pub(crate) peers: spread::Peers,
    /// Concurrent HTTP `/api/v2/fleet/sync` requests allowed to buffer/decode.
    sync_in_flight: std::sync::Arc<tokio::sync::Semaphore>,
    /// Per-device rate limit on checkpoint-sized or checkpoint-carrying syncs.
    checkpoint_sync_limit: Mutex<crate::auth::RateLimiter<crate::control::DeviceId>>,
    /// Phones waiting to join, memory only.
    joins: Mutex<joins::Joins>,
    /// The fleet folder's lock, which the daemon holds for its life.
    _lock: Option<lock::Lock>,
    /// The last write of the fleet's files failed: what is held is ahead
    /// of them, and the next change, even one that moves nothing, writes
    /// again.
    unsaved: AtomicBool,
    /// The suspensions `peers.json` holds (`store::save`).
    on_disk: Mutex<Suspensions>,
    /// Whether the log refuses changes for being full.
    full: full::Tracker,
    /// The checkpoints the log refuses, and what waits for its history.
    split: split::Tracker,
}

/// What removals are passed to: a member's daemon, or a plain host's
/// agent.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Holder {
    Host(HostId),
    Member(MemberId),
}

/// What `fleet scrub` opted out of (`fleet/scrubbed`): unsolicited
/// handovers are refused until a person explicitly asks to join, share,
/// or found again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Scrubbed {
    /// Block every unsolicited handover, whether a log was held, damaged,
    /// partially joining, or absent when scrubbed.
    All,
    /// Block every unsolicited handover except `FleetId`, which a person
    /// explicitly signed a join bundle for.
    Except(FleetId),
    /// Block every unsolicited handover except sharing as a host for
    /// `FleetId`, once an explicit Share handover began for it.
    ExceptHost(FleetId),
}

impl Scrubbed {
    pub(crate) fn blocks_member(self, fleet: FleetId) -> bool {
        match self {
            Self::All | Self::ExceptHost(_) => true,
            Self::Except(allowed) => allowed != fleet,
        }
    }

    pub(crate) fn blocks_host(self, fleet: FleetId) -> bool {
        match self {
            Self::All => true,
            Self::Except(allowed) | Self::ExceptHost(allowed) => allowed != fleet,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Inner {
    pub(crate) log: Option<Log>,
    /// The removals each peer said it holds, so none is sent twice.
    pub(crate) held: BTreeMap<Holder, BTreeSet<OpId>>,
    /// For each plain host, the members beyond those a removal names
    /// that its agent took with it (`Message::Also`), by removal: a
    /// removal whose reach grew since is sent again with the rest.
    pub(crate) held_also: BTreeMap<HostId, BTreeMap<OpId, BTreeSet<MemberId>>>,
    /// Members cut off by a removal whose history has not arrived, by the
    /// removal: kept after the removal expires from the pending pool,
    /// until its history arrives and settles it, its signer is no longer a
    /// member, or [`UNCONFIRMED_TTL_MS`] passes.
    pub(crate) unconfirmed: BTreeMap<OpId, Unconfirmed>,
    /// Older suspensions past what `unconfirmed` keeps per signer, folded
    /// per signer and target (`suspensions`).
    pub(crate) folded: suspensions::FoldedMap,
    /// Removals folded while they still wait in the pending pool, so they
    /// are not kept apart again; never saved, as the pool is not.
    pub(crate) folded_pending: BTreeSet<OpId>,
    /// Every tunnel key each computer member proved by finishing the
    /// tunnel's handshake here, at most [`MAX_PROVEN`] each: once it is
    /// removed, a desktop paired here one by one with any of them goes
    /// with it, keys it rotated away from included.
    pub(crate) proven: BTreeMap<MemberId, BTreeSet<[u8; 32]>>,
    /// With no fleet yet, the history of each fleet this computer is
    /// joining, as far as it arrived (`joining`): a history too large for
    /// one `fleet apply` comes over several. It grants nothing; it becomes
    /// the log once it admits this computer or shares it as a host.
    pub(crate) joining: BTreeMap<FleetId, joining::Joining>,
    /// Unsolicited handover block written by `fleet scrub`
    /// (`fleet/scrubbed`).
    pub(crate) scrubbed: Option<Scrubbed>,
    /// Removals plain hosts' agents reported suspending for that the log
    /// has not heard of, with when first and how many times
    /// (`plain::Unknown`).
    pub(crate) unknown: BTreeMap<OpId, plain::Unknown>,
    /// Highest sequence number this computer has signed in the fleet, so
    /// adopting a peer's checkpoint never reuses a sequence number.
    pub(crate) last_seq: u64,
    /// Unacknowledged `Body::Remove` proofs retained across checkpoint pruning
    /// so offline computers and plain hosts still receive them.
    pub(crate) retained_removals: BTreeMap<OpId, RetainedRemoval>,
    /// Retained `Body::Admit` proofs for live members that have not signed yet
    /// (`seq == 0`), so delayed joins still verify their join signature across
    /// checkpoints.
    pub(crate) retained_admissions: BTreeMap<MemberId, Op>,
}

impl Fleet {
    /// The fleet kept in `state_dir`, making this computer's fleet key the
    /// first time. Blocking.
    pub(crate) fn load(state_dir: &Path, now_ms: u64) -> Result<Self> {
        Self::load_with(state_dir, now_ms, None)
    }

    /// The fleet kept in `state_dir`, as the daemon loads it: holding the
    /// fleet folder's lock for as long as it lives, so `fleet apply` with
    /// no daemon cannot write the log under it. Waits for one already
    /// writing. Blocking.
    pub(crate) fn load_exclusive(state_dir: &Path, now_ms: u64) -> Result<Self> {
        let lock = lock::Lock::acquire(state_dir)?;
        Self::load_with(state_dir, now_ms, Some(lock))
    }

    /// The fleet as the daemon starts it. A fleet that does not load stays
    /// off until the daemon restarts, and what it let in over SSH goes
    /// (`keys`), failing closed. A fleet another process holds is not
    /// that: another daemon runs on this state directory, whose lines must
    /// stay, so this one does not start (`Error::Busy`) and changes
    /// nothing. Blocking.
    pub(crate) fn for_daemon(
        state_dir: &Path,
        now_ms: u64,
        keys: Option<&crate::ssh_access::AuthorizedKeys>,
    ) -> Result<Option<Self>> {
        match Self::load_exclusive(state_dir, now_ms) {
            Ok(fleet) => Ok(Some(fleet)),
            Err(Error::Busy) => Err(Error::Busy),
            Err(error) => {
                tracing::warn!(%error, "Could not load the fleet; it stays off until the daemon restarts");
                if let Some(keys) = keys {
                    let _ = keys.set_fleet(&[]);
                }
                Ok(None)
            }
        }
    }

    fn load_with(state_dir: &Path, now_ms: u64, lock: Option<lock::Lock>) -> Result<Self> {
        let key = store::load_or_create_key(state_dir)?;
        let me = member_id(&key);
        let mut inner = store::load(state_dir, now_ms)?;
        let on_disk = Mutex::new(Suspensions::of(&inner));
        // A history `fleet apply` brought while the daemon was stopped may
        // settle a suspension.
        suspensions::settle(&mut inner, now_ms, BTreeSet::new());
        let host = match crate::tls::Authority::stored_certificate(state_dir) {
            Ok(certificate) => certificate.map(|der| HostId(Sha256::digest(&der).into())),
            Err(error) => {
                // Fails closed: with no host id, it is no fleet host here.
                tracing::warn!(%error, "could not read the certificate authority for the fleet");
                None
            }
        };
        let hosted = match (store::load_hosted(state_dir)?, &inner.log) {
            (Some(fleet), Some(log)) => fleet == log.fleet().to_string(),
            _ => false,
        };
        Ok(Self {
            state_dir: state_dir.to_owned(),
            key,
            me,
            host,
            hosted: AtomicBool::new(hosted),
            inner: Mutex::new(inner),
            changed: watch::Sender::new(0),
            writing: Mutex::new(()),
            scrubbed: Mutex::new(None),
            inbound: tokio::sync::Semaphore::new(removals::CONCURRENT),
            peers: spread::Peers::default(),
            sync_in_flight: std::sync::Arc::new(tokio::sync::Semaphore::new(
                checkpoint::MAX_CONCURRENT_HTTP_SYNCS,
            )),
            checkpoint_sync_limit: Mutex::new(checkpoint::checkpoint_sync_limiter()),
            joins: Mutex::default(),
            _lock: lock,
            unsaved: AtomicBool::new(false),
            on_disk,
            full: full::Tracker::default(),
            split: split::Tracker::default(),
        })
    }

    pub(crate) fn me(&self) -> MemberId {
        self.me
    }

    /// This computer's host id, from its certificate authority, when it
    /// joined its fleet as a shared host: what it acts as without being a
    /// member. `None` for a computer that joined as a member, removed or
    /// not.
    pub(crate) fn host(&self) -> Option<HostId> {
        self.host.filter(|_| self.hosted.load(Ordering::SeqCst))
    }

    pub(crate) fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub(crate) fn key(&self) -> &SigningKey {
        &self.key
    }

    /// Bumped on every change to the log or to who is suspended.
    pub(crate) fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(crate) fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The phones waiting to join. Lock it after [`Fleet::inner`], never
    /// before.
    pub(crate) fn joins(&self) -> MutexGuard<'_, joins::Joins> {
        self.joins.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Members cut off now: those the log's live members removed in an
    /// operation whose history has not arrived. Folded into `unconfirmed`,
    /// which only an arrived history clears.
    pub(crate) fn suspended(&self) -> Vec<MemberId> {
        let inner = self.inner();
        let Some(log) = &inner.log else {
            return Vec::new();
        };
        // Only while the removal's signer is still a member, and never this
        // computer: a removal that cannot be checked yet only takes others'
        // access away here.
        let mut members = suspensions::suspended(&inner, log, crate::web::now_ms());
        members.retain(|member| *member != self.me && log.is_member(member));
        members.into_iter().collect()
    }

    /// Signs `body` as this computer, on everything the log holds, and
    /// keeps it. Blocking: it writes the log.
    pub(crate) fn sign(&self, body: Body, now_ms: u64) -> Result<Op> {
        self.note_signed(self.sign_for(body, 0, now_ms), now_ms)
    }

    /// Signs `admit` as [`Self::sign`] does, for a joiner whose build said
    /// it runs `level` ([`crate::control::fleet::exchange::LEVEL`]).
    pub(crate) fn admit(
        &self,
        admit: crate::control::fleet::Admit,
        level: u8,
        now_ms: u64,
    ) -> Result<Op> {
        self.note_signed(self.sign_for(Body::Admit(admit), level, now_ms), now_ms)
    }

    fn sign_for(&self, body: Body, joiner: u8, now_ms: u64) -> Result<Op> {
        let mut inner = self.inner();
        let before = inner.log.as_ref().ok_or(Error::NoFleet)?.clone();
        spread::room_for(self, &before, &body, joiner)?;
        let mut draft = before.clone();
        let mut last_seq = inner.last_seq;
        let pruned = checkpoint::ensure_room_before_sign(
            &mut draft,
            std::slice::from_ref(&body),
            self.me,
            &self.key,
            now_ms,
            &mut last_seq,
        )?;
        let op = checkpoint::draft_with_floor(&draft, self.me, now_ms, body, last_seq)
            .sign(&self.key)?;
        match draft.insert(op.clone(), now_ms)? {
            Inserted::Applied | Inserted::Known => {}
            Inserted::Pending => return Err(Error::NotApplied),
        }
        if pruned {
            checkpoint::retain_before_prune(&mut inner, &before, &draft, self.me);
        } else {
            checkpoint::gc_retained(&mut inner, &draft, self.me);
        }
        inner.last_seq = last_seq.max(op.unsigned().seq);
        inner.log = Some(draft);
        // Held at once even if the write fails: a removal cuts off now,
        // and the next change writes it.
        let saved = self.save(&inner);
        drop(inner);
        self.bump();
        saved?;
        Ok(op)
    }

    /// [`Fleet::sign_all`], not noting whether the log was full.
    fn sign_all_unchecked(
        &self,
        now_ms: u64,
        bodies: impl FnOnce(&Log) -> Vec<Body>,
    ) -> Result<Vec<Op>> {
        let mut inner = self.inner();
        let (bodies, before) = {
            let log = inner.log.as_ref().ok_or(Error::NoFleet)?;
            (bodies(log), log.clone())
        };
        let mut draft = before.clone();
        let mut last_seq = inner.last_seq;
        let pruned = checkpoint::ensure_room_before_sign(
            &mut draft,
            &bodies,
            self.me,
            &self.key,
            now_ms,
            &mut last_seq,
        )?;
        let mut signed = Vec::with_capacity(bodies.len());
        for body in bodies {
            spread::room_for(self, &draft, &body, 0)?;
            let op = checkpoint::draft_with_floor(&draft, self.me, now_ms, body, last_seq)
                .sign(&self.key)?;
            match draft.insert(op.clone(), now_ms)? {
                Inserted::Applied | Inserted::Known => {}
                Inserted::Pending => return Err(Error::NotApplied),
            }
            last_seq = last_seq.max(op.unsigned().seq);
            signed.push(op);
        }
        let kept_removals = inner.retained_removals.clone();
        let kept_admissions = inner.retained_admissions.clone();
        if pruned {
            checkpoint::retain_before_prune(&mut inner, &before, &draft, self.me);
        } else {
            checkpoint::gc_retained(&mut inner, &draft, self.me);
        }
        let kept = inner.log.replace(draft);
        let kept_seq = std::mem::replace(&mut inner.last_seq, last_seq);
        if let Err(error) = self.save(&inner) {
            // Unsaved, so not kept: what is held matches the file.
            inner.log = kept;
            inner.last_seq = kept_seq;
            inner.retained_removals = kept_removals;
            inner.retained_admissions = kept_admissions;
            return Err(error);
        }
        drop(inner);
        self.bump();
        Ok(signed)
    }

    /// Founds a fleet with `bundle`, this computer's, as its only member.
    pub(crate) fn found(&self, bundle: crate::control::fleet::Bundle, now_ms: u64) -> Result<()> {
        let mut inner = self.inner();
        self.release_if_left(&mut inner)?;
        if inner.log.is_some() {
            return Err(Error::InFleet);
        }
        if bundle.id() != self.me {
            return Err(Error::NotMine);
        }
        let op = Unsigned {
            fleet: FleetId([0; 32]),
            signer: self.me,
            seq: 1,
            issued_ms: now_ms,
            parents: Vec::new(),
            body: Body::Found(bundle),
        }
        .sign(&self.key)?;
        inner.log = Some(Log::found(op)?);
        inner.scrubbed = None;
        self.save(&inner)?;
        drop(inner);
        self.bump();
        Ok(())
    }

    /// Refuses an automatic invitation while a scrub guard blocks joining
    /// `fleet`: only an explicit invitation lifts a saved scrub guard.
    pub(crate) fn check_not_scrubbed(&self, fleet: FleetId) -> Result<()> {
        if self
            .inner()
            .scrubbed
            .is_some_and(|scrubbed| scrubbed.blocks_member(fleet))
        {
            return Err(Error::Scrubbed);
        }
        Ok(())
    }

    /// Narrows an active scrub guard to allow joining `fleet` once a person
    /// explicitly signs a bundle for it, keeping every other fleet blocked
    /// until a fleet is adopted. Blocking.
    pub(crate) fn allow_rejoin(&self, fleet: FleetId) -> Result<()> {
        let mut inner = self.inner();
        if inner.scrubbed.is_none() || inner.scrubbed == Some(Scrubbed::Except(fleet)) {
            return Ok(());
        }
        let next = Scrubbed::Except(fleet);
        store::save_scrubbed(&self.state_dir, next)?;
        inner.scrubbed = Some(next);
        Ok(())
    }

    /// Takes operations another member or a phone carried, as they arrived
    /// at `now_ms`; says how many were refused. With no fleet yet, it joins
    /// one only when the operations found it and admit this computer: a
    /// member admitted it, after a person's approval there. Blocking.
    // Phones' syncs on later branches call it; here only the Unix-only
    // fleet tests do, so a Windows test build sees it unused too.
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn receive(&self, ops: Vec<Op>, now_ms: u64) -> Result<usize> {
        self.receive_with_checkpoint(None, ops, now_ms)
    }

    /// [`Fleet::receive`] with an optional pruned checkpoint snapshot.
    pub(crate) fn receive_with_checkpoint(
        &self,
        checkpoint: Option<sync::DecodedCheckpoint>,
        ops: Vec<Op>,
        now_ms: u64,
    ) -> Result<usize> {
        self.receive_explained(checkpoint, ops, now_ms)
            .map(|(refused, _)| refused)
    }

    /// [`Fleet::receive_with_checkpoint`], also saying why operations were
    /// refused: each distinct rule that failed, for a phone to show. Blocking.
    pub(crate) fn receive_explained(
        &self,
        checkpoint: Option<sync::DecodedCheckpoint>,
        ops: Vec<Op>,
        now_ms: u64,
    ) -> Result<(usize, Vec<String>)> {
        self.receive_from(checkpoint, ops, &[], None, now_ms)
            .map(|(refused, _, reasons)| (refused, reasons))
    }

    /// [`Fleet::receive`] into the fleet `fleet` only: what a removal
    /// exchange passes, which began while this computer was in that fleet.
    /// After a scrub, or in another fleet, it is refused: an exchange
    /// never joins this computer to a fleet, so access a scrub took away
    /// cannot return through one still open. Blocking.
    /// A `checkpoint` comes with what a peer synced inside the tunnel when
    /// this log is behind the one it was pruned to (`spread`).
    pub(crate) fn receive_in(
        &self,
        fleet: FleetId,
        checkpoint: Option<sync::DecodedCheckpoint>,
        ops: Vec<Op>,
        now_ms: u64,
    ) -> Result<usize> {
        // Held across the check and the insert: a scrub waits for both.
        let _writing = self.writing();
        if self.inner().log.as_ref().map(Log::fleet) != Some(fleet) {
            return Err(Error::NoFleet);
        }
        self.receive_from(checkpoint, ops, &[], None, now_ms)
            .map(|(refused, _, _)| refused)
    }

    /// [`Fleet::receive`], from a caller whose heads are `caller`: with no
    /// fleet yet, a history that shares this computer as a host becomes
    /// the log only once it holds all of them, the caller's whole log, so
    /// the `Access` denials signed with the share have arrived too.
    /// `rejoin` is set only by an explicit host share, allowing a scrubbed
    /// host to accept that shared-host handover.
    /// Returns `(refused, capacity_refused, reasons)`.
    fn receive_from(
        &self,
        checkpoint: Option<sync::DecodedCheckpoint>,
        ops: Vec<Op>,
        caller: &[OpId],
        rejoin: Option<FleetId>,
        now_ms: u64,
    ) -> Result<(usize, usize, Vec<String>)> {
        let mut inner = self.inner();
        self.release_if_left(&mut inner)?;
        let before = inner.log.as_ref().map(|log| log.heads().to_vec());
        let before_root = inner.log.as_ref().and_then(|log| log.root().map(Op::id));
        let before_proofs = inner.log.as_ref().map(|log| {
            (
                log.root_link_proofs().count(),
                log.root_rotation_proofs().count(),
                log.root_host_removal_proofs().len(),
                log.root_host_removal_keys().count(),
            )
        });
        let kept = Suspensions::of(&inner);
        // The removals waiting now, to tell which this batch's history
        // refuses.
        let waiting = inner
            .log
            .as_mut()
            .map(|log| suspensions::waiting(log, now_ms))
            .unwrap_or_default();
        let (refused, full, reasons) = if inner.log.is_some() {
            let cp_refused = self.apply_incoming_checkpoint(&mut inner, checkpoint, now_ms);
            let Some(log) = inner.log.as_mut() else {
                return Err(Error::NoFleet);
            };
            let (results, full) = log.insert_all_checked(ops, now_ms);
            let log_clone = log.clone();
            checkpoint::gc_retained(&mut inner, &log_clone, self.me);
            let errors = results
                .iter()
                .filter_map(|(_, result)| result.as_ref().err());
            let mut reasons: BTreeSet<String> = errors.clone().map(ToString::to_string).collect();
            if cp_refused > 0 {
                reasons.insert(crate::control::fleet::Error::Checkpoint.to_string());
            }
            (
                cp_refused + errors.count(),
                full,
                reasons.into_iter().collect(),
            )
        } else {
            let Some((log, refused)) =
                self.join_parts(&mut inner, checkpoint, ops, caller, rejoin, now_ms)?
            else {
                // Kept, granting nothing, for the rest to arrive.
                let saved = self.save(&inner);
                drop(inner);
                saved?;
                return Err(Error::NotAdmitted);
            };
            inner.log = Some(log);
            inner.scrubbed = None;
            (refused, 0, Vec::new())
        };
        let gone = inner
            .log
            .as_mut()
            .map(|log| suspensions::refused(log, waiting, now_ms))
            .unwrap_or_default();
        suspensions::settle(&mut inner, now_ms, gone);
        let after = inner.log.as_ref().map(|log| log.heads().to_vec());
        let after_root = inner.log.as_ref().and_then(|log| log.root().map(Op::id));
        let after_proofs = inner.log.as_ref().map(|log| {
            (
                log.root_link_proofs().count(),
                log.root_rotation_proofs().count(),
                log.root_host_removal_proofs().len(),
                log.root_host_removal_keys().count(),
            )
        });
        // A suspension lifted, checkpoint adopted, or root proof merged is a change too.
        let changed = after != before
            || after_root != before_root
            || after_proofs != before_proofs
            || kept != Suspensions::of(&inner);
        let held = inner.log.as_ref().map(Log::fleet);
        self.full.received(held, full, changed, now_ms);
        if after_root != before_root {
            self.split.moved();
        }
        if let Some(log) = &inner.log {
            self.split.waiting(log, now_ms);
        }
        if changed || !inner.unconfirmed.is_empty() || !inner.folded.is_empty() || self.is_unsaved()
        {
            // What changed takes effect even if the write fails, which the
            // caller hears: a removal it does not see saved, it must not
            // count as held.
            let saved = self.save(&inner);
            drop(inner);
            if changed {
                self.bump();
            }
            saved?;
        }
        Ok((refused, full, reasons))
    }

    /// Takes what `fleet apply` carried and answers it from the log, or,
    /// while joining, from the history so far, so the member sends the
    /// rest. Blocking.
    /// A caller naming another fleet learns nothing of this one; while
    /// joining, the answer comes from the history of the fleet the caller
    /// names, or that its operations belong to. Every way the log arrives
    /// goes through here: sync, invitations, shares, and `fleet apply`
    /// with no daemon.
    pub(crate) fn apply(&self, apply: &sync::Apply, now_ms: u64) -> Result<sync::Applied> {
        // Asked what it holds, naming no fleet and handing nothing, a
        // computer in no fleet says so with an empty fleet rather than
        // failing: Sheprd asking over SSH then tells it from a machine
        // without this program, and may invite it.
        if apply.fleet.is_none()
            && apply.ops.is_empty()
            && apply.checkpoint.is_none()
            && self.inner().log.is_none()
        {
            return Ok(sync::Applied::default());
        }
        if let Some(named) = &apply.fleet
            && let Some(log) = &self.inner().log
            && *named != log.fleet().to_string()
        {
            return Err(Error::OtherFleet);
        }
        let heads = apply.heads()?;
        let ops = apply.ops()?;
        let checkpoint = apply.checkpoint_with_admissions()?;
        let peer = apply.peer.as_deref().map(sync::host).transpose()?;
        let named = match &apply.fleet {
            Some(named) => Some(sync::fleet(named)?),
            None => checkpoint
                .as_ref()
                .map(|cp| cp.op.unsigned().fleet)
                .or_else(|| ops.first().map(joining::fleet_of)),
        };
        // With no log yet, a caller naming a fleet hands over that fleet
        // alone: another fleet's history it carries, one this computer
        // once signed a join for, say, never becomes this computer's log.
        let (checkpoint, ops) = match (&apply.fleet, named) {
            (Some(_), Some(named)) if self.inner().log.is_none() => (
                checkpoint.filter(|cp| cp.op.unsigned().fleet == named),
                ops.into_iter()
                    .filter(|op| joining::fleet_of(op) == named)
                    .collect(),
            ),
            _ => (checkpoint, ops),
        };
        let rejoin = apply.rejoin.then_some(named).flatten();
        let (refused, full) = match self.receive_from(checkpoint, ops, &heads, rejoin, now_ms) {
            Ok((refused, full, _)) => (refused, full),
            Err(Error::NotAdmitted)
                if named.is_some_and(|named| self.inner().joining.contains_key(&named)) =>
            {
                (0, 0)
            }
            Err(error) => return Err(error),
        };
        // Checked again under the lock the answer is read under: another
        // fleet's history may have become the log since the check above,
        // and a caller handing over one fleet learns nothing of another.
        let inner = self.inner();
        let log = match (&inner.log, named) {
            (Some(log), Some(named)) if log.fleet() != named => return Err(Error::OtherFleet),
            // Removed while its answer was on its way: it gets its removal
            // alone (`sync::removal_for`), never what came after.
            (Some(log), _) if peer.is_some_and(|peer| !log.state().hosts.contains_key(&peer)) => {
                return Err(Error::HostRemoved);
            }
            (Some(log), _) => log,
            (None, named) => named
                .and_then(|named| inner.joining.get(&named))
                .map(|joining| &joining.log)
                .ok_or(Error::NoFleet)?,
        };
        let mut applied = sync::answer(log, &heads, refused).with_full(full);
        if let Some(cp) = applied.checkpoint.take() {
            applied.checkpoint = Some(Box::new(
                cp.with_admissions(checkpoint::encoded_admissions(&inner, log)),
            ));
        }
        Ok(applied)
    }

    /// Ages what waits on time alone, at `now_ms`: removals waiting for
    /// their history leave the pending pool, suspensions past
    /// [`UNCONFIRMED_TTL_MS`] end, and logs past the proactive threshold are
    /// checkpointed and pruned. Blocking.
    pub(crate) fn tick(&self, now_ms: u64) -> Result<()> {
        let before = self.suspended();
        let mut inner = self.inner();
        let Some(log) = inner.log.as_mut() else {
            return Ok(());
        };
        let _ = log.insert_all(Vec::new(), now_ms);
        self.split.waiting(log, now_ms);
        let kept = Suspensions::of(&inner);
        suspensions::settle(&mut inner, now_ms, BTreeSet::new());
        let pruned = self.maybe_proactive_checkpoint(&mut inner, now_ms);
        let saved = if !pruned && kept == Suspensions::of(&inner) {
            Ok(())
        } else {
            self.save(&inner)
        };
        drop(inner);
        if pruned || self.suspended() != before {
            self.bump();
        }
        saved
    }

    /// Records that `member` proved `tunnel` by finishing the tunnel's
    /// handshake here. Blocking.
    /// Whether the key is kept: past [`MAX_PROVEN`] it is not, and the
    /// caller revokes its pairing at once instead, so no key a member
    /// proved is ever forgotten while a pairing with it stands.
    pub(crate) fn proved(&self, member: MemberId, tunnel: [u8; 32]) -> Result<bool> {
        // One step with a scrub, which collects, revokes, and forgets what
        // was proved under the same lock: a proof never lands between.
        let _writing = self.writing();
        let mut inner = self.inner();
        // Scrubbed meanwhile: nothing is kept, and the caller revokes the
        // pairing itself.
        if inner.log.is_none() {
            return Ok(false);
        }
        let keys = inner.proven.entry(member).or_default();
        if keys.contains(&tunnel) {
            return Ok(true);
        }
        if keys.len() >= MAX_PROVEN {
            return Ok(false);
        }
        keys.insert(tunnel);
        self.save(&inner)?;
        Ok(true)
    }

    /// Forgets what `member` proved, once its desktops are revoked.
    /// Blocking.
    pub(crate) fn forget_proven(&self, member: &MemberId) -> Result<()> {
        let mut inner = self.inner();
        if inner.proven.remove(member).is_none() {
            return Ok(());
        }
        self.save(&inner)
    }

    /// Every tunnel key a member proved here: what scrubbing the fleet
    /// revokes pairings for first, as if every member were removed.
    pub(crate) fn proven_keys(&self) -> Vec<[u8; 32]> {
        self.inner().proven.values().flatten().copied().collect()
    }

    /// Forgets the fleet: its log, which removals each peer holds, the
    /// suspensions waiting for history, and the keys members proved. The
    /// key stays: a fleet founded or joined later is another one, where it
    /// was never removed. Callers revoke the proven keys' pairings first
    /// ([`Fleet::proven_keys`]), and remove what the fleet wrote after
    /// ([`scrub::live`]). Blocking.
    ///
    /// What is held goes only once its file is gone: a log left on disk is
    /// the fleet the daemon reads at its next start, so it stays the fleet
    /// here too, and a peers file that stays keeps the keys to revoke.
    /// `session` is the client port of the fleet SSH session that asked,
    /// if one did: that one session may finish reading the answer.
    pub(crate) fn scrub(&self, session: Option<u16>) -> Result<()> {
        *self.scrubbed.lock().unwrap_or_else(PoisonError::into_inner) =
            session.map(|session| (std::time::Instant::now(), session));
        let mut inner = self.inner();
        let previous = inner.scrubbed;
        // Persist the scrub guard before deleting the log so a write failure
        // (e.g. full disk) never leaves neither log nor guard after restart.
        store::save_scrubbed(&self.state_dir, Scrubbed::All)?;
        // Kept when its file stays: the error is reported, and the role
        // with it.
        if let Err(error) = store::remove_log(&self.state_dir) {
            match previous {
                Some(prev) => {
                    let _ = store::save_scrubbed(&self.state_dir, prev);
                }
                None => {
                    let _ = store::clear_scrubbed(&self.state_dir);
                }
            }
            return Err(error);
        }
        inner.log = None;
        // A fleet joined later is joined afresh, as a member or a host.
        self.hosted.store(false, Ordering::SeqCst);
        let removed = store::remove_peers(&self.state_dir);
        if removed.is_ok() {
            *inner = Inner::default();
            // The peers file is gone with its suspensions: a later save
            // has none on disk to keep.
            *self.on_disk.lock().unwrap_or_else(PoisonError::into_inner) = Suspensions::default();
        }
        inner.scrubbed = Some(Scrubbed::All);
        drop(inner);
        self.bump();
        removed
    }

    /// Held while what the log grants is read and written.
    pub(crate) fn writing(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How long the fleet SSH session whose client port on loopback is
    /// `session` may still run after a scrub cut it off: what is left of
    /// [`SCRUB_GRACE`], only for the session that asked for the scrub, and
    /// only while this computer is in no fleet again. Every other session
    /// ends at once; access is gone already and no new session starts.
    pub(crate) fn scrub_grace(&self, session: u16) -> Option<std::time::Duration> {
        let in_fleet = self.inner().log.is_some();
        let mut scrubbed = self.scrubbed.lock().unwrap_or_else(PoisonError::into_inner);
        let (at, asked) = (*scrubbed)?;
        let left = SCRUB_GRACE.checked_sub(at.elapsed()).filter(|_| !in_fleet);
        if left.is_none() {
            *scrubbed = None;
        }
        left.filter(|_| asked == session)
    }

    pub(crate) fn bump(&self) {
        self.changed
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    fn save(&self, inner: &Inner) -> Result<()> {
        // Taken only while `inner` is held, so never out of order.
        let mut on_disk = self.on_disk.lock().unwrap_or_else(PoisonError::into_inner);
        let saved = store::save(&self.state_dir, inner, &mut on_disk);
        self.unsaved.store(saved.is_err(), Ordering::SeqCst);
        saved
    }

    /// Whether the last write of the fleet's files failed.
    pub(crate) fn is_unsaved(&self) -> bool {
        self.unsaved.load(Ordering::SeqCst)
    }
}

/// The first bytes of a fleet session this computer opens with
/// `purpose`: the purpose byte, then the proof that the device in the
/// session whose handshake hash is `hash` holds this computer's fleet key
/// (`control::fleet::removal`). Blocking: it reads the fleet key.
pub(crate) fn opening(
    state_dir: &Path,
    purpose: u8,
    hash: &[u8; 32],
) -> crate::desktop::Result<Vec<u8>> {
    let key = store::load_or_create_key(state_dir)?;
    let mut bytes = vec![purpose];
    bytes.extend_from_slice(&crate::control::fleet::removal::prove(&key, hash));
    Ok(bytes)
}

fn member_id(key: &SigningKey) -> MemberId {
    let point = key.verifying_key().to_sec1_point(true);
    MemberId(Sha256::digest(point.as_bytes()).into())
}

// Every test here runs members on loopback with a `USER`: Unix only.
#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
