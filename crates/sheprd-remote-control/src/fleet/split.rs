//! Checkpoints this log refuses, and operations whose history never comes:
//! what a split fleet looks like from here. Members that checkpoint
//! different histories at about the same time each refuse the other's, so
//! neither takes the other's changes. Each refusal is logged with its
//! reason, within a budget, and one that lasts shows in `fleet status` and
//! Settings > Fleet.
//!
//! Memory only and kept per fleet, as [`super::full`] is.

use crate::{
    auth::RateLimiter,
    control::fleet::{FleetId, Log, Op, OpId, SplitView},
};
use std::{
    collections::BTreeMap,
    fmt::Display,
    sync::{Mutex, MutexGuard, PoisonError},
};

/// How long refusals, or waiting operations, last before they show: a peer
/// that is only behind is refused too, until it catches up.
pub(super) const SHOWN_AFTER_MS: u64 = 30 * 60 * 1000;
/// How long after its last refusal a checkpoint is still held against the
/// peers that sent it. They compare logs every 10 minutes or so.
const FORGOTTEN_AFTER_MS: u64 = 30 * 60 * 1000;
/// Checkpoints remembered, the latest refused first.
const MAX_ROOTS: usize = 8;
/// One line per checkpoint in this long.
const LOG_EACH_MS: u64 = 60 * 60 * 1000;
/// And this many lines at once whatever the checkpoint, one more every
/// [`LOG_REFILL_MS`]: a peer making new ones cannot flood the log.
const LOG_BURST: u32 = 8;
const LOG_REFILL_MS: u64 = 10 * 60 * 1000;

#[derive(Debug)]
struct Refused {
    last_ms: u64,
    reason: String,
}

#[derive(Debug)]
struct Inner {
    fleet: Option<FleetId>,
    /// The latest checkpoints refused, at most [`MAX_ROOTS`].
    refused: BTreeMap<OpId, Refused>,
    /// The first and latest refusal without a break, whatever the
    /// checkpoint: kept apart from `refused`, so a split into more sides
    /// than it holds still ages.
    refusing_ms: Option<(u64, u64)>,
    /// Since when operations have waited for their parents without a break.
    waiting_since_ms: Option<u64>,
    each: RateLimiter<OpId>,
    all: RateLimiter<()>,
    /// Lines left out since the last one written.
    unlogged: u64,
}

#[derive(Debug)]
pub(super) struct Tracker(Mutex<Inner>);

impl Default for Tracker {
    fn default() -> Self {
        Self(Mutex::new(Inner {
            fleet: None,
            refused: BTreeMap::new(),
            refusing_ms: None,
            waiting_since_ms: None,
            each: RateLimiter::new(1, LOG_EACH_MS, 64),
            all: RateLimiter::new(LOG_BURST, LOG_REFILL_MS, 1),
            unlogged: 0,
        }))
    }
}

impl Tracker {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Logs that a log starting at `ours` refused `checkpoint` at `now_ms`,
    /// unless its budget is spent. Whether it was logged.
    pub(super) fn log(
        &self,
        checkpoint: &Op,
        ours: Option<OpId>,
        reason: &dyn Display,
        now_ms: u64,
    ) -> bool {
        let mut inner = self.inner();
        let id = checkpoint.id();
        if !inner.each.allow(id, now_ms) || !inner.all.allow((), now_ms) {
            inner.unlogged = inner.unlogged.saturating_add(1);
            return false;
        }
        let unlogged = std::mem::take(&mut inner.unlogged);
        drop(inner);
        tracing::warn!(
            %reason,
            theirs = %id.short(),
            signer = %checkpoint.signer().short(),
            ours = %ours.map_or_else(|| "none".to_owned(), |root| root.short()), // i18n: data
            unlogged,
            "refused a fleet checkpoint"
        );
        true
    }

    /// [`Tracker::log`], also keeping the refusal for `fleet status`. Only
    /// for a checkpoint proved to be this log's fleet's
    /// ([`crate::control::fleet::Refusal::splits`]).
    pub(super) fn refused(
        &self,
        checkpoint: &Op,
        ours: Option<OpId>,
        reason: &dyn Display,
        now_ms: u64,
    ) {
        {
            let mut inner = self.inner();
            inner.serve(checkpoint.unsigned().fleet);
            inner.refusing_ms = Some(match inner.refusing_ms {
                Some((since, last)) if now_ms.saturating_sub(last) <= FORGOTTEN_AFTER_MS => {
                    (since, last.max(now_ms))
                }
                _ => (now_ms, now_ms),
            });
            let entry = inner
                .refused
                .entry(checkpoint.id())
                .or_insert_with(|| Refused {
                    last_ms: now_ms,
                    reason: String::new(),
                });
            entry.last_ms = entry.last_ms.max(now_ms);
            entry.reason = reason.to_string();
            if inner.refused.len() > MAX_ROOTS
                && let Some(oldest) = inner
                    .refused
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_ms)
                    .map(|(id, _)| *id)
            {
                inner.refused.remove(&oldest);
            }
        }
        self.log(checkpoint, ours, reason, now_ms);
    }

    /// The log starts from another checkpoint now: what it refused before
    /// no longer says anything.
    pub(super) fn moved(&self) {
        self.inner().forget_refused();
    }

    /// Keeps whether operations wait for their parents in `log`.
    pub(super) fn waiting(&self, log: &Log, now_ms: u64) {
        let mut inner = self.inner();
        inner.serve(log.fleet());
        if log.pending() == 0 {
            inner.waiting_since_ms = None;
        } else {
            inner.waiting_since_ms.get_or_insert(now_ms);
        }
    }

    /// What `fleet status` shows for `log` at `now_ms`: the checkpoints it
    /// has refused for a while, and since when operations have waited.
    pub(super) fn view(&self, log: &Log, now_ms: u64) -> (Option<SplitView>, Option<u64>) {
        let inner = self.inner();
        if inner.fleet != Some(log.fleet()) {
            return (None, None);
        }
        let recent = |last_ms: u64| now_ms.saturating_sub(last_ms) <= FORGOTTEN_AFTER_MS;
        let split = inner
            .refusing_ms
            .filter(|(since, last)| last.saturating_sub(*since) >= SHOWN_AFTER_MS && recent(*last))
            .and_then(|(since_ms, last_ms)| {
                let latest = inner.refused.values().max_by_key(|entry| entry.last_ms)?;
                Some(SplitView {
                    since_ms,
                    last_ms,
                    root: log.root().map(|root| root.id().to_string()),
                    others: inner
                        .refused
                        .iter()
                        .filter(|(_, entry)| recent(entry.last_ms))
                        .map(|(id, _)| id.to_string())
                        .collect(),
                    reason: latest.reason.clone(),
                })
            });
        let stuck = inner
            .waiting_since_ms
            .filter(|since| log.pending() > 0 && now_ms.saturating_sub(*since) >= SHOWN_AFTER_MS);
        (split, stuck)
    }
}

impl super::Fleet {
    /// Whether the fleet split from `log`, this computer's, and since when
    /// operations have waited there for history that never came.
    pub(super) fn split(&self, log: &Log, now_ms: u64) -> (Option<SplitView>, Option<u64>) {
        self.split.view(log, now_ms)
    }
}

impl Inner {
    fn forget_refused(&mut self) {
        self.refused.clear();
        self.refusing_ms = None;
    }

    /// Starts over when what is kept is another fleet's.
    fn serve(&mut self, fleet: FleetId) {
        if self.fleet != Some(fleet) {
            self.fleet = Some(fleet);
            self.forget_refused();
            self.waiting_since_ms = None;
        }
    }
}
