//! Whether this computer's fleet log refuses changes because it is full,
//! so Settings > Fleet can say so rather than only the daemon's log.
//! Memory only: a restarted daemon starts clear and notices again at the
//! next refusal. Kept per fleet, so a fleet founded or joined after
//! leaving a full one never inherits its warning.

use super::{Error, Fleet, Result};
use crate::control::fleet::{Body, FleetId, FullView, Log, Op};
use std::sync::{Mutex, PoisonError};

/// The refusals since the log of the fleet named last took a change.
#[derive(Debug, Default)]
pub(super) struct Tracker(Mutex<Option<(FleetId, FullView)>>);

impl Tracker {
    /// Counts `count` refusals by `fleet`'s log at `now_ms`.
    fn refused(&self, fleet: FleetId, count: usize, now_ms: u64) {
        if count == 0 {
            return;
        }
        let count = u64::try_from(count).unwrap_or(u64::MAX);
        let mut full = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let start = FullView {
            since_ms: now_ms,
            last_ms: now_ms,
            refusals: 0,
        };
        if full.as_ref().is_none_or(|(held, _)| *held != fleet) {
            *full = Some((fleet, start));
        }
        if let Some((_, view)) = full.as_mut() {
            view.last_ms = view.last_ms.max(now_ms);
            view.refusals = view.refusals.saturating_add(count);
        }
    }

    /// The log took a change, or was trimmed: it is not full.
    pub(super) fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// What `fleet status` shows for `fleet`.
    fn view(&self, fleet: FleetId) -> Option<FullView> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .filter(|(held, _)| *held == fleet)
            .map(|(_, view)| view)
    }

    /// Keeps what receiving into `fleet`'s log at `now_ms` came to: `full`
    /// operations refused for capacity, and whether the log `changed`.
    pub(super) fn received(&self, fleet: Option<FleetId>, full: usize, changed: bool, now_ms: u64) {
        match fleet {
            Some(fleet) if full > 0 => self.refused(fleet, full, now_ms),
            _ if changed => self.clear(),
            _ => {}
        }
    }
}

impl Fleet {
    /// Keeps what signing at `now_ms` came to: refused as full, or taken.
    pub(super) fn note_signed<T>(&self, result: Result<T>, now_ms: u64) -> Result<T> {
        match &result {
            Ok(_) => self.full.clear(),
            Err(Error::Log(crate::control::fleet::Error::Full)) => {
                let fleet = self.inner().log.as_ref().map(Log::fleet);
                if let Some(fleet) = fleet {
                    self.full.refused(fleet, 1, now_ms);
                }
            }
            Err(_) => {}
        }
        result
    }

    /// Signs what `bodies` makes of the log as this computer, in order,
    /// each on the one before, and keeps them all or none: one the log
    /// refuses leaves the log, and the file, as they were. Blocking: it
    /// writes the log.
    pub(crate) fn sign_all(
        &self,
        now_ms: u64,
        bodies: impl FnOnce(&Log) -> Vec<Body>,
    ) -> Result<Vec<Op>> {
        self.note_signed(self.sign_all_unchecked(now_ms, bodies), now_ms)
    }

    /// Whether `fleet`'s log, this computer's, refuses changes for being
    /// full.
    pub(crate) fn full(&self, fleet: FleetId) -> Option<FullView> {
        self.full.view(fleet)
    }
}
