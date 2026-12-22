//! The viewer window's Take Over / Release button.
//!
//! Pressing it asks the menu bar's worker for the human lease (or to give it
//! back). The button shows the request at once and settles when the lease
//! the worker publishes changes, or reports that it did not within a few
//! seconds.

use std::time::{Duration, Instant};

/// How long a request may take before the window says it did not happen.
const SWITCH_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the window keeps saying so.
const STALLED_NOTICE: Duration = Duration::from_secs(6);

/// What the button offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlButton {
    TakeOver,
    TakingOver,
    Release,
    Releasing,
}

impl ControlButton {
    pub fn label(self) -> &'static str {
        match self {
            Self::TakeOver => "Take Over",
            Self::TakingOver => "Taking Over…",
            Self::Release => "Release",
            Self::Releasing => "Releasing…",
        }
    }

    /// Whether a press does anything: not while a request is under way.
    pub fn enabled(self) -> bool {
        matches!(self, Self::TakeOver | Self::Release)
    }
}

/// Tracks the person's latest request against the published lease.
#[derive(Debug, Default)]
pub struct ControlSwitch {
    /// Whether they asked for control, and when.
    requested: Option<(bool, Instant)>,
    /// The target that timed out, and when the notice started.
    stalled: Option<(bool, Instant)>,
}

impl ControlSwitch {
    /// The button was pressed while the menu bar did (or did not) hold the
    /// lease. Returns whether to take control (`true`) or release it, or
    /// `None` while an earlier request is still under way.
    pub fn press(&mut self, controlling: bool, now: Instant) -> Option<bool> {
        if !self.button(controlling, now).enabled() {
            return None;
        }
        self.requested = Some((!controlling, now));
        self.stalled = None;
        Some(!controlling)
    }

    /// The button for the current lease, settling a request that finished or
    /// timed out.
    pub fn button(&mut self, controlling: bool, now: Instant) -> ControlButton {
        if let Some((want, at)) = self.requested {
            if want == controlling {
                self.requested = None;
                self.stalled = None;
            } else if now.saturating_duration_since(at) >= SWITCH_TIMEOUT {
                self.requested = None;
                self.stalled = Some((want, now));
            } else if want {
                return ControlButton::TakingOver;
            } else {
                return ControlButton::Releasing;
            }
        }
        if let Some((want, at)) = self.stalled
            && (want == controlling || now.saturating_duration_since(at) >= STALLED_NOTICE)
        {
            self.stalled = None;
        }
        if controlling {
            ControlButton::Release
        } else {
            ControlButton::TakeOver
        }
    }

    /// Whether the last request did not happen in time, for a while after.
    pub fn stalled(&self, now: Instant) -> bool {
        self.stalled
            .is_some_and(|(_, at)| now.saturating_duration_since(at) < STALLED_NOTICE)
    }
}

#[cfg(test)]
mod tests;
