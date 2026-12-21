//! Per-pane disk transcript cache coordination (pure state; actual disk I/O
//! happens off the UI thread in [`crate::chat::cache`]).

use super::{ChatPane, Chats};
use crate::chat::{Target, cache::CachedTranscript};
use sheprd_chat_protocol::Status;
use std::time::{Duration, Instant};

/// Wait after an idle/non-working update before flushing the transcript cache.
const CACHE_IDLE_DEBOUNCE: Duration = Duration::from_secs(1);
/// Maximum wait during a long running turn before checkpointing to disk.
const CACHE_WORKING_INTERVAL: Duration = Duration::from_secs(10);
/// Cap on detached/rested cache writes queued in one poll tick.
const MAX_QUEUED_WRITES: usize = 32;

/// Lifecycle of the one-time disk cache lookup for a cold `herdr-acp` pane.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::chat) enum CacheLookup {
    /// No disk cache lookup needed (cache disabled, observed pane, or revived
    /// from in-memory `Resting`).
    #[default]
    None,
    /// Waiting for the window to dispatch the async background read.
    Pending,
    /// Async background read is in flight.
    Loading,
    /// Async background read has finished (hit or miss).
    Done,
}

impl ChatPane {
    /// Whether this pane is waiting for its initial disk-cache lookup before
    /// dialing so the live connection can send `since: Some(cursor)`.
    pub(in crate::chat) fn cache_pending(&self) -> bool {
        matches!(
            self.cache_lookup,
            CacheLookup::Pending | CacheLookup::Loading
        )
    }

    /// Applies a transcript loaded from the local disk cache if no live
    /// snapshot has arrived first. Returns whether the pane state changed.
    pub(in crate::chat) fn seed_from_cache(
        &mut self,
        cached: CachedTranscript,
        shown: bool,
    ) -> bool {
        // An empty local snapshot can predate a first turn on another
        // device. Wait for the live transcript instead of flashing home.
        if self.session.synced() || (self.target.is_local() && cached.transcript.entries.is_empty())
        {
            return false;
        }
        self.session
            .seed_cached(cached.cursor, cached.transcript, cached.history_loaded);
        self.cache_saved_change = self.session.changes();
        self.cache_dirty_since = None;
        self.syncing = true;
        self.loading_since = None;
        self.loading_shown = false;
        if shown {
            self.sync_view();
        } else {
            self.view_stale = true;
        }
        true
    }

    /// Snapshot payload ready to persist if this pane is a native ACP chat
    /// with unsaved transcript changes.
    pub(super) fn dirty_cache_snapshot(&self) -> Option<(Target, CachedTranscript)> {
        if self.target.existing.is_some() {
            return None;
        }
        let cursor = self.session.since()?;
        if !self.session.synced() || self.session.changes() == self.cache_saved_change {
            return None;
        }
        Some((
            self.target.clone(),
            CachedTranscript {
                cursor,
                transcript: self.session.transcript().clone(),
                history_loaded: self.session.history_loaded(),
            },
        ))
    }
}

impl Chats {
    /// Enables or disables disk cache lookups for newly attached cold panes.
    pub(in crate::chat) fn set_cache_enabled(&mut self, enabled: bool) {
        self.cache_enabled = enabled;
    }

    /// Whether chats attached from now on start with the rail closed.
    pub(in crate::chat) fn set_rail_starts_closed(&mut self, closed: bool) {
        self.rail_starts_closed = closed;
    }

    /// Marks `pane`'s pending cache lookup as `Pending` when appropriate.
    pub(super) fn maybe_mark_cache_pending(&self, pane: &mut ChatPane, now: Instant) {
        if self.cache_enabled && pane.target.existing.is_none() && !pane.session.synced() {
            pane.cache_lookup = CacheLookup::Pending;
            pane.loading_since.get_or_insert(now);
            pane.loading_shown = pane.loading_at(now);
        }
    }

    /// Claims cold panes waiting for a disk cache lookup and transitions them
    /// to `Loading` so the window can spawn their background reads.
    pub(in crate::chat) fn take_cache_lookups(&mut self) -> Vec<Target> {
        let mut lookups = Vec::new();
        for pane in &mut self.panes {
            if pane.cache_lookup == CacheLookup::Pending {
                pane.cache_lookup = CacheLookup::Loading;
                lookups.push(pane.target.clone());
            }
        }
        lookups
    }

    /// Completes a background cache lookup for `target`, seeding its transcript
    /// on a cache hit if no live snapshot has arrived yet. The chat may have
    /// moved to another route of its host meanwhile; it is the same chat, and
    /// left waiting on the read it would never dial.
    pub(in crate::chat) fn finish_cache_lookup(
        &mut self,
        target: &Target,
        loaded: Option<CachedTranscript>,
        shown: bool,
    ) -> bool {
        let Some(pane) = self
            .panes
            .iter_mut()
            .find(|pane| pane.target.same_chat(target))
        else {
            return false;
        };
        pane.cache_lookup = CacheLookup::Done;
        match loaded {
            Some(cached) => pane.seed_from_cache(cached, shown),
            None => false,
        }
    }

    /// Queues a cache write for `pane` when it is being rested.
    pub(super) fn queue_cache_write_for(&mut self, pane: &mut ChatPane) {
        if !self.cache_enabled || self.pending_cache_writes.len() >= MAX_QUEUED_WRITES {
            return;
        }
        if let Some(entry) = pane.dirty_cache_snapshot() {
            pane.cache_saved_change = pane.session.changes();
            pane.cache_dirty_since = None;
            self.pending_cache_writes.push(entry);
        }
    }

    /// Collects debounced cache writes from live panes plus any writes queued
    /// when panes were rested.
    pub(in crate::chat) fn take_cache_writes(
        &mut self,
        now: Instant,
    ) -> Vec<(Target, CachedTranscript)> {
        if !self.cache_enabled {
            self.pending_cache_writes.clear();
            return Vec::new();
        }
        let mut writes = std::mem::take(&mut self.pending_cache_writes);
        for pane in &mut self.panes {
            if pane.target.existing.is_some() || !pane.session.live() {
                continue;
            }
            let current = pane.session.changes();
            if current == pane.cache_saved_change {
                pane.cache_dirty_since = None;
                continue;
            }
            let dirty_since = *pane.cache_dirty_since.get_or_insert(now);
            let first_save = pane.cache_saved_change == (0, 0);
            let elapsed = now.saturating_duration_since(dirty_since);
            let threshold = if pane.session.transcript().status == Status::Working {
                CACHE_WORKING_INTERVAL
            } else {
                CACHE_IDLE_DEBOUNCE
            };
            if (first_save || elapsed >= threshold)
                && let Some(cursor) = pane.session.since()
            {
                writes.push((
                    pane.target.clone(),
                    CachedTranscript {
                        cursor,
                        transcript: pane.session.transcript().clone(),
                        history_loaded: pane.session.history_loaded(),
                    },
                ));
                pane.cache_saved_change = current;
                pane.cache_dirty_since = None;
            }
        }
        writes
    }
}
