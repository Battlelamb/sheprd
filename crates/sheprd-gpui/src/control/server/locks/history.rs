//! Bounded history of recently released file locks so sibling agents in a
//! shared worktree can see who edited a file even after a turn-scoped or manual
//! lock ended.

use super::{
    engine::{LockRecord, OwnerKey, OwnerMeta},
    path::NormalizedPath,
};
use crate::control::protocol::locks::{LockProvenance, LockReleaseKind, RecentLockEntry};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// Maximum number of recent lock releases retained in memory.
const MAX_RECENT_LOCKS: usize = 256;
/// How long a released lock remains visible for sibling attribution (60 minutes).
const RECENT_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Debug)]
struct RecentLockRecord {
    endpoint: String,
    path: NormalizedPath,
    owner: OwnerKey,
    owner_meta: OwnerMeta,
    provenance: LockProvenance,
    reason: Option<String>,
    outcome: LockReleaseKind,
    released_at: Instant,
}

impl RecentLockRecord {
    fn to_entry(&self, now: Instant) -> RecentLockEntry {
        RecentLockEntry {
            endpoint: self.endpoint.clone(),
            path: self.path.as_str().to_owned(),
            owner: self.owner.to_info(&self.owner_meta),
            provenance: self.provenance,
            reason: self.reason.clone(),
            outcome: self.outcome,
            released_seconds_ago: now.saturating_duration_since(self.released_at).as_secs(),
        }
    }
}

/// Bounded ring of recently ended locks, newest at the back.
#[derive(Default)]
pub(super) struct LockHistory {
    entries: VecDeque<RecentLockRecord>,
}

impl LockHistory {
    pub(super) fn record(&mut self, lock: &LockRecord, outcome: LockReleaseKind, now: Instant) {
        self.prune(now);
        // Deduplicate by (endpoint, path, owner) so repeated turn-scoped hook
        // edits on the same file refresh the timestamp instead of filling the buffer.
        self.entries.retain(|existing| {
            !(existing.endpoint == lock.endpoint
                && existing.path == lock.path
                && existing.owner == lock.owner)
        });
        if self.entries.len() >= MAX_RECENT_LOCKS {
            self.entries.pop_front();
        }
        self.entries.push_back(RecentLockRecord {
            endpoint: lock.endpoint.clone(),
            path: lock.path.clone(),
            owner: lock.owner.clone(),
            owner_meta: lock.owner_meta.clone(),
            provenance: lock.provenance,
            reason: lock.reason.clone(),
            outcome,
            released_at: now,
        });
    }

    pub(super) fn prune(&mut self, now: Instant) {
        while let Some(front) = self.entries.front() {
            if now.saturating_duration_since(front.released_at) > RECENT_TTL {
                self.entries.pop_front();
            } else {
                break;
            }
        }
    }

    /// Lists recently released locks, newest first, optionally scoped to
    /// `endpoint` and `root`.
    pub(super) fn list(
        &mut self,
        endpoint: &str,
        root: Option<&NormalizedPath>,
        all: bool,
        now: Instant,
    ) -> Vec<RecentLockEntry> {
        self.prune(now);
        self.entries
            .iter()
            .rev()
            .filter(|entry| {
                all || (entry.endpoint == endpoint
                    && root.is_none_or(|r| entry.path.conflicts_with(r)))
            })
            .map(|entry| entry.to_entry(now))
            .collect()
    }

    /// Recently released locks by other owners overlapping `paths`, newest first.
    pub(super) fn matching(
        &mut self,
        endpoint: &str,
        exclude_owner: Option<&OwnerKey>,
        paths: &[NormalizedPath],
        now: Instant,
    ) -> Vec<RecentLockEntry> {
        self.prune(now);
        self.entries
            .iter()
            .rev()
            .filter(|entry| {
                entry.endpoint == endpoint
                    && exclude_owner.is_none_or(|owner| *owner != entry.owner)
                    && paths.iter().any(|req| entry.path.conflicts_with(req))
            })
            .map(|entry| entry.to_entry(now))
            .collect()
    }
}
