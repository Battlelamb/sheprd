//! One reversible transition drives both the chip fill and the send arrow.
use crate::motion;
use std::time::{Duration, Instant};

const HOVER: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Hover {
    inside: bool,
    from: f32,
    since: Option<Instant>,
}

impl Hover {
    pub(super) fn set(&mut self, inside: bool, now: Instant, reduced: bool) {
        self.from = self.frame(now, reduced).0;
        self.inside = inside;
        self.since = (!reduced).then_some(now);
    }

    /// Fill fraction, arrow offset in pixels, and whether to draw another frame.
    pub(super) fn frame(&self, now: Instant, reduced: bool) -> (f32, f32, bool) {
        let target = if self.inside { 1. } else { 0. };
        if reduced {
            return (target, 0., false);
        }
        let progress = self
            .since
            .and_then(|since| motion::progress(since, now, HOVER));
        let fill = self.from + (target - self.from) * progress.unwrap_or(1.);
        (fill, -2. * fill, progress.is_some())
    }
}

#[cfg(test)]
mod tests;
