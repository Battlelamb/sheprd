//! Pure, deterministic lock table and Wait-For Graph (WFG) deadlock detector.
//!
//! All time-dependent operations accept an explicit `Instant`, and all live-owner
//! queries accept closures so every invariant can be exhaustively tested without
//! timers, sockets, or GPUI windows.

mod types;

pub(crate) use types::{
    ClaimOutcome, ClaimRequest, DeadlockReport, LockEvent, OwnerKey, OwnerMeta, ReleaseError,
    WaiterGuard,
};
pub(super) use types::{LockRecord, WaitEntry};

use super::{
    history::LockHistory,
    path::{NormalizedPath, collapse_paths},
};
use crate::control::protocol::locks::{
    LockConflict, LockEntry, LockOwnerInfo, LockProvenance, LockReleaseKind, LockWaiterInfo,
    MAX_ACTIVE_LOCKS, RecentLockEntry,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Grace window for a CLI `--wait` client polling in 5s progress chunks so it
/// keeps its FIFO queue position between consecutive calls.
const WAIT_SEQUENCE_GRACE: Duration = Duration::from_secs(2);
/// Maximum buffered lock events waiting for `events.rs` to drain.
const MAX_BUFFERED_EVENTS: usize = 128;

/// Centralized app-thread lock table and Wait-For Graph.
#[derive(Default)]
pub(crate) struct LockTable {
    pub(super) locks: Vec<LockRecord>,
    pub(super) waiters: Vec<WaitEntry>,
    next_waiter_id: u64,
    next_sequence: u64,
    recent_sequences: BTreeMap<(String, OwnerKey, Vec<NormalizedPath>), (u64, Instant)>,
    last_statuses: BTreeMap<OwnerKey, String>,
    events: VecDeque<LockEvent>,
    history: LockHistory,
    pub(super) revision: u64,
    last_notified_revision: u64,
}

impl gpui::Global for LockTable {}

impl LockTable {
    pub(super) fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Returns whether lock or waiter state changed since the last UI notification.
    pub(crate) fn take_ui_changed(&mut self) -> bool {
        if self.revision != self.last_notified_revision {
            self.last_notified_revision = self.revision;
            true
        } else {
            false
        }
    }

    pub(super) fn push_event(&mut self, subject: impl Into<String>, detail: impl Into<String>) {
        self.bump_revision();
        if self.events.len() >= MAX_BUFFERED_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(LockEvent {
            subject: subject.into(),
            detail: detail.into(),
        });
    }

    pub(crate) fn drain_events(&mut self) -> Vec<LockEvent> {
        self.events.drain(..).collect()
    }

    pub(super) fn prune_cancelled_waiters(&mut self, now: Instant) {
        let before = self.waiters.len();
        self.waiters
            .retain(|waiter| waiter.alive.load(Ordering::Acquire));
        if self.waiters.len() != before {
            self.bump_revision();
        }
        self.recent_sequences
            .retain(|_, (_, expires)| *expires > now);
    }

    /// Removes locks whose idle TTL has elapsed.
    pub(crate) fn prune_expired(&mut self, now: Instant) -> usize {
        self.prune_cancelled_waiters(now);
        self.history.prune(now);
        let before = self.locks.len();
        let mut expired = Vec::new();
        self.locks.retain(|lock| {
            if lock.expires_at > now {
                true
            } else {
                expired.push(lock.clone());
                false
            }
        });
        for lock in &expired {
            self.history.record(lock, LockReleaseKind::Expired, now);
            let owner = lock.owner.to_info(&lock.owner_meta).display_name();
            self.push_event(lock.path.as_str().to_owned(), format!("expired ({owner})"));
        }
        if !expired.is_empty() {
            self.refresh_waiter_edges(now);
        }
        before - self.locks.len()
    }

    /// Removes all locks and waiters owned by panes/terminals that are no longer live.
    pub(crate) fn prune_dead_owners(
        &mut self,
        is_live: impl Fn(&OwnerKey) -> bool,
        now: Instant,
    ) -> usize {
        self.prune_cancelled_waiters(now);
        let mut released = Vec::new();
        self.locks.retain(|lock| {
            if is_live(&lock.owner) {
                true
            } else {
                released.push(lock.clone());
                false
            }
        });
        self.waiters.retain(|waiter| is_live(&waiter.owner));
        self.last_statuses.retain(|owner, _| is_live(owner));
        for lock in &released {
            self.history.record(lock, LockReleaseKind::PaneClosed, now);
            let owner = lock.owner.to_info(&lock.owner_meta).display_name();
            self.push_event(
                lock.path.as_str().to_owned(),
                format!("released (pane closed: {owner})"),
            );
        }
        if !released.is_empty() {
            self.refresh_waiter_edges(now);
        }
        released.len()
    }

    /// Refreshes live owner metadata (`label`, `agent_status`, `blocked`) and
    /// auto-releases `Hook`-provenance locks when an owner transitions from
    /// `working` to `idle` or `done`.
    pub(crate) fn sync_owner_states(
        &mut self,
        lookup: impl Fn(&OwnerKey) -> Option<OwnerMeta>,
        now: Instant,
    ) {
        self.prune_cancelled_waiters(now);
        let mut owners: BTreeSet<OwnerKey> = self.locks.iter().map(|l| l.owner.clone()).collect();
        for waiter in &self.waiters {
            owners.insert(waiter.owner.clone());
        }
        let mut turn_ended = Vec::new();
        for owner in owners {
            let Some(meta) = lookup(&owner) else {
                continue;
            };
            if let Some(status) = meta.agent_status.as_deref() {
                let prev = self.last_statuses.get(&owner).map(String::as_str);
                if prev == Some("working") && matches!(status, "idle" | "done") {
                    turn_ended.push(owner.clone());
                }
                self.last_statuses.insert(owner.clone(), status.to_owned());
            }
            for lock in &mut self.locks {
                if lock.owner == owner {
                    lock.owner_meta = meta.clone();
                }
            }
            for waiter in &mut self.waiters {
                if waiter.owner == owner {
                    waiter.owner_meta = meta.clone();
                }
            }
        }
        for owner in turn_ended {
            let _ = self.release(None, &owner, &[], true, true, now);
        }
    }

    /// Whether `owner` currently holds any lock on `endpoint` that overlaps `paths`.
    fn owner_holds_overlapping(
        &self,
        endpoint: &str,
        owner: &OwnerKey,
        paths: &[NormalizedPath],
    ) -> bool {
        self.locks.iter().any(|lock| {
            lock.endpoint == endpoint
                && lock.owner == *owner
                && paths.iter().any(|path| lock.path.conflicts_with(path))
        })
    }

    /// Computes both direct lock conflicts and FIFO barrier waiters blocking
    /// `requester` for `paths` on `endpoint`.
    fn blockers_for(
        &self,
        endpoint: &str,
        requester: &OwnerKey,
        paths: &[NormalizedPath],
        requester_sequence: Option<u64>,
        now: Instant,
    ) -> (Vec<LockConflict>, Vec<OwnerKey>, Vec<LockOwnerInfo>) {
        let mut conflicts = Vec::new();
        let mut blocker_keys = Vec::new();
        let mut queued_behind = Vec::new();

        for req_path in paths {
            for lock in &self.locks {
                if lock.endpoint == endpoint
                    && lock.owner != *requester
                    && lock.path.conflicts_with(req_path)
                {
                    conflicts.push(LockConflict {
                        requested_path: req_path.as_str().to_owned(),
                        held_path: lock.path.as_str().to_owned(),
                        holder: lock.owner.to_info(&lock.owner_meta),
                        provenance: lock.provenance,
                        reason: lock.reason.clone(),
                        remaining_seconds: lock.expires_at.saturating_duration_since(now).as_secs(),
                    });
                    if !blocker_keys.contains(&lock.owner) {
                        blocker_keys.push(lock.owner.clone());
                    }
                }
            }
        }

        // FIFO barrier: an earlier waiter W blocks brand-new requesters on
        // overlapping paths so broad-scope claims (e.g. `.` for git commit)
        // never starve. Requesters that already hold something W is waiting on
        // bypass the barrier on free paths so they can finish without a fake cycle.
        for waiter in &self.waiters {
            if !waiter.alive.load(Ordering::Acquire)
                || waiter.endpoint != endpoint
                || waiter.owner == *requester
            {
                continue;
            }
            if let Some(seq) = requester_sequence
                && waiter.sequence >= seq
            {
                continue;
            }
            let overlaps = paths
                .iter()
                .any(|req| waiter.paths.iter().any(|wp| wp.conflicts_with(req)));
            if !overlaps {
                continue;
            }
            if self.owner_holds_overlapping(endpoint, requester, &waiter.paths) {
                continue;
            }
            if !blocker_keys.contains(&waiter.owner) {
                blocker_keys.push(waiter.owner.clone());
            }
            let info = waiter.owner.to_info(&waiter.owner_meta);
            if !queued_behind.contains(&info) {
                queued_behind.push(info);
            }
        }

        (conflicts, blocker_keys, queued_behind)
    }

    pub(super) fn refresh_waiter_edges(&mut self, now: Instant) {
        self.prune_cancelled_waiters(now);
        let snapshot: Vec<(u64, String, OwnerKey, Vec<NormalizedPath>, u64)> = self
            .waiters
            .iter()
            .map(|w| {
                (
                    w.id,
                    w.endpoint.clone(),
                    w.owner.clone(),
                    w.paths.clone(),
                    w.sequence,
                )
            })
            .collect();
        for (id, endpoint, owner, paths, seq) in snapshot {
            let (_, blockers, _) = self.blockers_for(&endpoint, &owner, &paths, Some(seq), now);
            if let Some(entry) = self.waiters.iter_mut().find(|w| w.id == id) {
                entry.blocked_by = blockers;
            }
        }
    }

    /// Attempts an atomic all-or-nothing claim of `req.paths`.
    pub(crate) fn try_claim(&mut self, req: ClaimRequest, now: Instant) -> ClaimOutcome {
        self.prune_expired(now);
        let paths = collapse_paths(req.paths);
        let effective_seq = req.waiter_sequence.or_else(|| {
            self.recent_sequences
                .get(&(req.endpoint.clone(), req.owner.clone(), paths.clone()))
                .filter(|(_, exp)| *exp > now)
                .map(|(seq, _)| *seq)
        });

        let (conflicts, _, queued_behind) =
            self.blockers_for(&req.endpoint, &req.owner, &paths, effective_seq, now);
        if !conflicts.is_empty() || !queued_behind.is_empty() {
            let any_holder_blocked = conflicts.iter().any(|c| c.holder.blocked);
            return ClaimOutcome::Conflict {
                conflicts,
                queued_behind,
                any_holder_blocked,
            };
        }

        // Check capacity counting only net new records.
        let mut net_new = 0usize;
        for path in &paths {
            let covered_by_existing = self.locks.iter().any(|lock| {
                lock.endpoint == req.endpoint
                    && lock.owner == req.owner
                    && lock.path.is_prefix_of(path)
                    && (lock.provenance == LockProvenance::Manual
                        || req.provenance == LockProvenance::Hook)
            });
            if !covered_by_existing {
                net_new += 1;
            }
        }
        if self.locks.len() + net_new > MAX_ACTIVE_LOCKS {
            return ClaimOutcome::CapacityFull;
        }

        let expires_at = now + req.ttl;
        for path in &paths {
            // If caller already holds an ancestor with equal-or-stronger provenance,
            // renew that ancestor instead of creating a redundant child lock.
            if let Some(parent) = self.locks.iter_mut().find(|lock| {
                lock.endpoint == req.endpoint
                    && lock.owner == req.owner
                    && lock.path.is_prefix_of(path)
                    && (lock.provenance == LockProvenance::Manual
                        || req.provenance == LockProvenance::Hook)
            }) {
                parent.expires_at = parent.expires_at.max(expires_at);
                parent.owner_meta = req.owner_meta.clone();
                if parent.provenance == req.provenance && req.reason.is_some() {
                    parent.reason = req.reason.clone();
                }
                continue;
            }

            // Same-owner broader claims only subsume child locks of equal or weaker
            // provenance: a Manual claim may absorb redundant Hook child locks, but
            // a temporary Hook claim keeps existing Manual child locks separate so
            // turn-end release drops only the Hook scope.
            self.locks.retain(|lock| {
                let is_subsumed = lock.endpoint == req.endpoint
                    && lock.owner == req.owner
                    && path.is_prefix_of(&lock.path)
                    && (req.provenance == LockProvenance::Manual
                        || lock.provenance == LockProvenance::Hook);
                !is_subsumed
            });

            self.locks.push(LockRecord {
                endpoint: req.endpoint.clone(),
                path: path.clone(),
                owner: req.owner.clone(),
                owner_meta: req.owner_meta.clone(),
                provenance: req.provenance,
                reason: req.reason.clone(),
                expires_at,
            });
        }

        self.recent_sequences
            .remove(&(req.endpoint.clone(), req.owner.clone(), paths.clone()));
        if let Some(seq) = req.waiter_sequence {
            self.waiters.retain(|w| {
                !(w.endpoint == req.endpoint && w.owner == req.owner && w.sequence == seq)
            });
        }
        self.refresh_waiter_edges(now);

        let owner_name = req.owner.to_info(&req.owner_meta).display_name();
        for path in &paths {
            self.push_event(
                path.as_str().to_owned(),
                format!("acquired by {owner_name} ({})", req.provenance.name()),
            );
        }

        let entries: Vec<LockEntry> = self
            .locks
            .iter()
            .filter(|lock| {
                lock.endpoint == req.endpoint
                    && lock.owner == req.owner
                    && paths.iter().any(|p| lock.path.is_prefix_of(p))
            })
            .map(|lock| lock.to_entry(now))
            .collect();
        ClaimOutcome::Granted(entries)
    }

    /// Runs exact Wait-For Graph cycle detection before parking `owner`.
    /// If adding `owner -> blocked_by` creates any 2-way or N-way cycle, rejects
    /// immediately with the full cycle report and never modifies `waiters`.
    pub(crate) fn register_waiter(
        &mut self,
        endpoint: &str,
        owner: OwnerKey,
        owner_meta: OwnerMeta,
        paths: Vec<NormalizedPath>,
        now: Instant,
    ) -> Result<(WaiterGuard, u64), Box<DeadlockReport>> {
        self.prune_expired(now);
        self.refresh_waiter_edges(now);
        let paths = collapse_paths(paths);

        let sequence = self
            .recent_sequences
            .get(&(endpoint.to_owned(), owner.clone(), paths.clone()))
            .filter(|(_, exp)| *exp > now)
            .map(|(seq, _)| *seq)
            .unwrap_or_else(|| {
                self.next_sequence += 1;
                self.next_sequence
            });

        let (_, blocked_by, _) = self.blockers_for(endpoint, &owner, &paths, Some(sequence), now);

        if let Some(cycle_hops) = self.find_cycle(&owner, &blocked_by) {
            let requester_info = owner.to_info(&owner_meta);
            let requester_holds: Vec<String> = self
                .locks
                .iter()
                .filter(|l| l.endpoint == endpoint && l.owner == owner)
                .map(|l| l.path.as_str().to_owned())
                .collect();
            let requester_wants: Vec<String> =
                paths.iter().map(|p| p.as_str().to_owned()).collect();
            let mut cycle = vec![(requester_info.clone(), requester_wants.clone())];
            for (hop, waiter_id) in cycle_hops {
                if let Some(waiter) = self
                    .waiters
                    .iter()
                    .find(|w| w.id == waiter_id && w.owner == hop)
                {
                    cycle.push((
                        waiter.owner.to_info(&waiter.owner_meta),
                        waiter.paths.iter().map(|p| p.as_str().to_owned()).collect(),
                    ));
                }
            }
            let report = DeadlockReport {
                requester: requester_info,
                requester_holds,
                requester_wants,
                cycle,
            };
            self.push_event(
                paths
                    .first()
                    .map_or_else(|| ".".to_owned(), |p| p.as_str().to_owned()),
                report.format_message(),
            );
            return Err(Box::new(report));
        }

        self.next_waiter_id += 1;
        let id = self.next_waiter_id;
        let alive = Arc::new(AtomicBool::new(true));
        self.waiters.push(WaitEntry {
            id,
            sequence,
            endpoint: endpoint.to_owned(),
            owner: owner.clone(),
            owner_meta,
            paths: paths.clone(),
            blocked_by,
            since: now,
            alive: Arc::clone(&alive),
        });
        self.recent_sequences.insert(
            (endpoint.to_owned(), owner, paths),
            (sequence, now + WAIT_SEQUENCE_GRACE),
        );
        self.bump_revision();
        self.refresh_waiter_edges(now);
        Ok((WaiterGuard { alive }, sequence))
    }

    /// Refreshes the 2s FIFO grace window when a 5s progress chunk expires so
    /// the caller keeps its queue slot on the immediate retry.
    pub(crate) fn touch_waiter_grace(
        &mut self,
        endpoint: &str,
        owner: &OwnerKey,
        paths: &[NormalizedPath],
        seq: u64,
        now: Instant,
    ) {
        self.recent_sequences.insert(
            (
                endpoint.to_owned(),
                owner.clone(),
                collapse_paths(paths.to_vec()),
            ),
            (seq, now + WAIT_SEQUENCE_GRACE),
        );
    }

    /// BFS from `initial_blockers` across all active waiters' `blocked_by` edges.
    /// Returns the shortest chain `[(h1, waiter_id1), ...]` where the last hop waits on `target`.
    fn find_cycle(
        &self,
        target: &OwnerKey,
        initial_blockers: &[OwnerKey],
    ) -> Option<Vec<(OwnerKey, u64)>> {
        let mut queue: VecDeque<OwnerKey> = VecDeque::new();
        let mut parent: BTreeMap<OwnerKey, Option<(OwnerKey, u64)>> = BTreeMap::new();

        for blocker in initial_blockers {
            if blocker == target {
                return Some(Vec::new());
            }
            if !parent.contains_key(blocker) {
                parent.insert(blocker.clone(), None);
                queue.push_back(blocker.clone());
            }
        }

        while let Some(current) = queue.pop_front() {
            for entry in self
                .waiters
                .iter()
                .filter(|w| w.alive.load(Ordering::Acquire) && w.owner == current)
            {
                for next in &entry.blocked_by {
                    if next == target {
                        let mut path = vec![(current.clone(), entry.id)];
                        let mut cursor = &current;
                        while let Some(Some((prev, prev_waiter_id))) = parent.get(cursor) {
                            path.push((prev.clone(), *prev_waiter_id));
                            cursor = prev;
                        }
                        path.reverse();
                        return Some(path);
                    }
                    if !parent.contains_key(next) {
                        parent.insert(next.clone(), Some((current.clone(), entry.id)));
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        None
    }

    /// Releases locks owned by `owner`. Returns `ReleaseError::OwnedByOther` if
    /// an explicit path is held by another owner and not by `owner`.
    pub(crate) fn release(
        &mut self,
        endpoint: Option<&str>,
        owner: &OwnerKey,
        paths: &[NormalizedPath],
        all: bool,
        hook_only: bool,
        now: Instant,
    ) -> Result<Vec<String>, ReleaseError> {
        self.prune_expired(now);

        if !all {
            for req in paths {
                let owned_here = self.locks.iter().any(|lock| {
                    endpoint.is_none_or(|ep| lock.endpoint == ep)
                        && lock.owner == *owner
                        && lock.path.conflicts_with(req)
                });
                if !owned_here
                    && let Some(other) = self.locks.iter().find(|lock| {
                        endpoint.is_none_or(|ep| lock.endpoint == ep)
                            && lock.owner != *owner
                            && lock.path.conflicts_with(req)
                    })
                {
                    let holder = other.owner.to_info(&other.owner_meta).display_name();
                    return Err(ReleaseError::OwnedByOther(format!(
                        "{} is locked by {holder} ({}); use `sheprd lock unlock --force` to break another pane's lock",
                        other.path.as_str(),
                        other.provenance.name()
                    )));
                }
            }
        }

        let mut removed = Vec::new();
        let mut ended = Vec::new();
        self.locks.retain(|lock| {
            let matches_owner =
                endpoint.is_none_or(|ep| lock.endpoint == ep) && lock.owner == *owner;
            let matches_provenance = !hook_only || lock.provenance == LockProvenance::Hook;
            let matches_path = all || paths.iter().any(|req| req.is_prefix_of(&lock.path));
            if matches_owner && matches_provenance && matches_path {
                removed.push(lock.path.as_str().to_owned());
                ended.push(lock.clone());
                false
            } else {
                true
            }
        });

        let (outcome, reason) = if hook_only {
            (LockReleaseKind::TurnEnded, "released (turn ended)")
        } else {
            (LockReleaseKind::Released, "released")
        };
        for lock in &ended {
            self.history.record(lock, outcome, now);
            self.push_event(lock.path.as_str().to_owned(), reason);
        }
        if !removed.is_empty() {
            self.refresh_waiter_edges(now);
        }
        Ok(removed)
    }

    /// Recently released locks in the same scope (or all checkouts when `all`).
    pub(crate) fn recent(
        &mut self,
        endpoint: &str,
        root: Option<&NormalizedPath>,
        all: bool,
        now: Instant,
    ) -> Vec<RecentLockEntry> {
        self.prune_expired(now);
        self.history.list(endpoint, root, all, now)
    }

    /// Recently released locks by other owners overlapping `paths`.
    pub(crate) fn recent_for(
        &mut self,
        endpoint: &str,
        owner: Option<&OwnerKey>,
        paths: &[NormalizedPath],
        now: Instant,
    ) -> Vec<RecentLockEntry> {
        self.prune_expired(now);
        self.history.matching(endpoint, owner, paths, now)
    }

    /// Non-mutating check for conflicts against other owners.
    pub(crate) fn check(
        &mut self,
        endpoint: &str,
        owner: Option<&OwnerKey>,
        paths: &[NormalizedPath],
        now: Instant,
    ) -> Vec<LockConflict> {
        self.prune_expired(now);
        let mut conflicts = Vec::new();
        for req in paths {
            for lock in &self.locks {
                let same_owner = owner.is_some_and(|o| *o == lock.owner);
                if lock.endpoint == endpoint && !same_owner && lock.path.conflicts_with(req) {
                    conflicts.push(LockConflict {
                        requested_path: req.as_str().to_owned(),
                        held_path: lock.path.as_str().to_owned(),
                        holder: lock.owner.to_info(&lock.owner_meta),
                        provenance: lock.provenance,
                        reason: lock.reason.clone(),
                        remaining_seconds: lock.expires_at.saturating_duration_since(now).as_secs(),
                    });
                }
            }
        }
        conflicts
    }

    /// Lists active locks and waiters, optionally filtered to `endpoint` and `root`.
    pub(crate) fn list(
        &mut self,
        endpoint: &str,
        root: Option<&NormalizedPath>,
        all: bool,
        now: Instant,
    ) -> (Vec<LockEntry>, Vec<LockWaiterInfo>) {
        self.prune_expired(now);
        self.refresh_waiter_edges(now);
        let locks = self
            .locks
            .iter()
            .filter(|lock| {
                all || (lock.endpoint == endpoint
                    && root.is_none_or(|r| lock.path.conflicts_with(r)))
            })
            .map(|lock| lock.to_entry(now))
            .collect();

        let waiters = self
            .waiters
            .iter()
            .filter(|w| {
                w.alive.load(Ordering::Acquire)
                    && (all
                        || (w.endpoint == endpoint
                            && root.is_none_or(|r| w.paths.iter().any(|p| p.conflicts_with(r)))))
            })
            .map(|w| {
                let blocked_by = w
                    .blocked_by
                    .iter()
                    .map(|key| {
                        let meta = self
                            .locks
                            .iter()
                            .find(|l| l.owner == *key)
                            .map(|l| &l.owner_meta)
                            .or_else(|| {
                                self.waiters
                                    .iter()
                                    .find(|other| other.owner == *key)
                                    .map(|other| &other.owner_meta)
                            })
                            .cloned()
                            .unwrap_or_default();
                        key.to_info(&meta)
                    })
                    .collect();
                LockWaiterInfo {
                    endpoint: w.endpoint.clone(),
                    owner: w.owner.to_info(&w.owner_meta),
                    paths: w.paths.iter().map(|p| p.as_str().to_owned()).collect(),
                    waiting_seconds: now.saturating_duration_since(w.since).as_secs(),
                    blocked_by,
                }
            })
            .collect();
        (locks, waiters)
    }

    /// Locks overlapping `paths` on `endpoint` (for force-unlock preview/confirmation),
    /// paired with whether `caller_owner` (compared by full `OwnerKey`, including
    /// `daemon`) owns every matching lock.
    pub(crate) fn matching_for_unlock(
        &mut self,
        endpoint: &str,
        caller_owner: Option<&OwnerKey>,
        paths: &[NormalizedPath],
        now: Instant,
    ) -> (Vec<LockEntry>, bool) {
        self.prune_expired(now);
        let mut entries = Vec::new();
        let mut caller_owns_all = caller_owner.is_some();
        for lock in &self.locks {
            if lock.endpoint == endpoint && paths.iter().any(|p| lock.path.conflicts_with(p)) {
                if caller_owner != Some(&lock.owner) {
                    caller_owns_all = false;
                }
                entries.push(lock.to_entry(now));
            }
        }
        let owns_all = !entries.is_empty() && caller_owns_all;
        (entries, owns_all)
    }

    /// Breaks all locks (any owner) on `endpoint` overlapping `paths`.
    pub(crate) fn force_unlock(
        &mut self,
        endpoint: &str,
        paths: &[NormalizedPath],
        now: Instant,
    ) -> Vec<String> {
        self.prune_expired(now);
        let mut removed = Vec::new();
        let mut ended = Vec::new();
        self.locks.retain(|lock| {
            let matches =
                lock.endpoint == endpoint && paths.iter().any(|p| lock.path.conflicts_with(p));
            if matches {
                removed.push(lock.path.as_str().to_owned());
                ended.push(lock.clone());
                false
            } else {
                true
            }
        });
        for lock in &ended {
            self.history
                .record(lock, LockReleaseKind::ForceUnlocked, now);
            self.push_event(lock.path.as_str().to_owned(), "force-unlocked");
        }
        if !removed.is_empty() {
            self.refresh_waiter_edges(now);
        }
        removed
    }

    /// Formats a human-readable conflict summary including `blocked` warnings.
    pub(crate) fn format_conflict(
        conflicts: &[LockConflict],
        queued_behind: &[LockOwnerInfo],
        any_holder_blocked: bool,
    ) -> String {
        let mut parts = Vec::new();
        for conflict in conflicts {
            let mut item = format!(
                "{} locked by {} ({}, {}s left",
                conflict.held_path,
                conflict.holder.display_name(),
                conflict.provenance.name(),
                conflict.remaining_seconds,
            );
            if let Some(reason) = &conflict.reason {
                item.push_str(&format!(", reason: {reason}"));
            }
            if conflict.holder.blocked {
                item.push_str(", holder=blocked waiting on user input");
            }
            item.push(')');
            parts.push(item);
        }
        for waiter in queued_behind {
            parts.push(format!("queued behind {}", waiter.display_name()));
        }
        let mut summary = parts.join("; ");
        if any_holder_blocked && !summary.contains("holder=blocked") {
            summary.push_str(" (holder=blocked waiting on user input)");
        }
        summary
    }
}
