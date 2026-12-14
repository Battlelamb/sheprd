//! A rail section takes its starting position once, when it first appears.
//! Later clicks in other chats only affect sections yet to appear.

use crate::motion::Toggle;
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RailSection {
    Subagents,
    Shells,
    Monitors,
    Plan,
    Changed,
    PullRequests,
    Tasks,
    Automations,
    #[cfg(feature = "reviews")]
    Reviews,
    /// Last, so the other sections keep the indexes their ids are made of.
    MainCi,
    Shared,
}

/// How many sections there are, for the folds kept per section.
const SECTIONS: usize = RailSection::ALL.len();

impl RailSection {
    const ALL: &[Self] = &[
        Self::Subagents,
        Self::Shells,
        Self::Monitors,
        Self::Plan,
        Self::Changed,
        Self::PullRequests,
        Self::Tasks,
        Self::Automations,
        #[cfg(feature = "reviews")]
        Self::Reviews,
        Self::MainCi,
        Self::Shared,
    ];

    pub(crate) const fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Default)]
pub(crate) struct RailFolds {
    /// A section may arrive long after the chat, e.g. when a PR is opened.
    sections: [Cell<Option<Toggle>>; SECTIONS],
    /// Whether a section lists what ended; it starts folded away.
    ended: [Toggle; SECTIONS],
}

impl RailFolds {
    pub(crate) fn section(&self, section: RailSection, starts_open: bool) -> Toggle {
        let slot = &self.sections[section.index()];
        slot.get().unwrap_or_else(|| {
            let mut fold = Toggle::default();
            fold.set(starts_open, crate::motion::now(), true);
            slot.set(Some(fold));
            fold
        })
    }

    pub(crate) fn toggle(&mut self, section: RailSection, now: Instant) -> bool {
        let mut fold = self.section(section, true);
        fold.set(!fold.is_open(), now, false);
        self.sections[section.index()].set(Some(fold));
        fold.is_open()
    }

    pub(crate) fn ended_is_open(&self, section: RailSection) -> bool {
        self.ended[section.index()].is_open()
    }

    pub(crate) fn ended_shown(&self, section: RailSection, now: Instant) -> f32 {
        self.ended[section.index()].shown(now)
    }

    pub(crate) fn toggle_ended(&mut self, section: RailSection, now: Instant) {
        let fold = &mut self.ended[section.index()];
        let open = !fold.is_open();
        fold.set(open, now, false);
    }

    /// Whether anything is still opening or closing.
    pub(crate) fn moving(&self, now: Instant) -> bool {
        self.ended.iter().any(|fold| fold.moving(now))
            || self
                .sections
                .iter()
                .filter_map(Cell::get)
                .any(|fold| fold.moving(now))
    }
}

#[cfg(test)]
mod tests;
