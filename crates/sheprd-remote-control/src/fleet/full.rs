//! Whether this computer's fleet log refuses changes because it is full,
//! so Settings > Fleet can say so rather than only the daemon's log.
//! Memory only: a restarted daemon starts clear and notices again at the
//! next refusal.

use super::{Error, Fleet, Result};
use crate::control::fleet::{Body, FullView, Log, Op};
use std::sync::{Mutex, PoisonError};

/// The refusals since the log last took a change.
#[derive(Debug, Default)]
pub(super) struct Tracker(Mutex<Option<FullView>>);

impl Tracker {
    /// Counts one refusal, or more, at `now_ms`.
    pub(super) fn refused(&self, count: usize, now_ms: u64) {
        if count == 0 {
            return;
        }
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        let mut full = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let view = full.get_or_insert(FullView {
            since_ms: now_ms,
            last_ms: now_ms,
            refusals: 0,
        });
        view.last_ms = view.last_ms.max(now_ms);
        view.refusals = view.refusals.saturating_add(count);
    }

    /// The log took a change, or was trimmed: it is not full.
    pub(super) fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// What `fleet status` shows.
    pub(super) fn view(&self) -> Option<FullView> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps what signing at `now_ms` came to: refused as full, or taken.
    pub(super) fn signed<T>(&self, result: Result<T>, now_ms: u64) -> Result<T> {
        match &result {
            Ok(_) => self.clear(),
            Err(Error::Log(crate::control::fleet::Error::Full)) => self.refused(1, now_ms),
            Err(_) => {}
        }
        result
    }

    /// Keeps what receiving at `now_ms` came to: `full` operations refused
    /// for capacity, and whether the log `changed`.
    pub(super) fn received(&self, full: usize, changed: bool, now_ms: u64) {
        if full > 0 {
            self.refused(full, now_ms);
        } else if changed {
            self.clear();
        }
    }
}

impl Fleet {
    /// Signs what `bodies` makes of the log as this computer, in order,
    /// each on the one before, and keeps them all or none: one the log
    /// refuses leaves the log, and the file, as they were. Blocking: it
    /// writes the log.
    pub(crate) fn sign_all(
        &self,
        now_ms: u64,
        bodies: impl FnOnce(&Log) -> Vec<Body>,
    ) -> Result<Vec<Op>> {
        self.full
            .signed(self.sign_all_unchecked(now_ms, bodies), now_ms)
    }

    /// Whether this computer's log refuses changes for being full.
    pub(crate) fn full(&self) -> Option<FullView> {
        self.full.view()
    }
}
