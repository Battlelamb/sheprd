//! How long relay routes that do not answer wait before the next check. Each
//! check is a dial, and a relay allows only so many per network address, so
//! hosts that are off would otherwise use up what reachable hosts need.

use super::probe::PROBE_INTERVAL;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// The longest wait between checks of a relay route that never answers.
pub(super) const MAX_WAIT: Duration = Duration::from_secs(30 * 60);

/// Relay targets whose last checks went unanswered. An answer removes one.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unanswered(HashMap<String, Miss>);

#[derive(Clone, Copy, Debug)]
struct Miss {
    in_a_row: u32,
    due: Instant,
}

impl Unanswered {
    /// Records one check of `target`. Each unanswered one in a row doubles
    /// the wait, up to [`MAX_WAIT`].
    pub(super) fn note(&mut self, target: &str, answered: bool, now: Instant) {
        if answered {
            self.0.remove(target);
            return;
        }
        let in_a_row = self
            .0
            .get(target)
            .map_or(1, |miss| miss.in_a_row.saturating_add(1));
        let wait = PROBE_INTERVAL
            .saturating_mul(1 << in_a_row.min(16))
            .min(MAX_WAIT);
        let due = now + wait;
        self.0.insert(target.to_owned(), Miss { in_a_row, due });
    }

    pub(super) fn due(&self, target: &str, now: Instant) -> bool {
        self.0.get(target).is_none_or(|miss| now >= miss.due)
    }

    /// Checks every route again next time: the network changed, or the user
    /// asked.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
