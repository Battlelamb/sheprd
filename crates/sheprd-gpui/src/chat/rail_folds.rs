//! Which sections of a chat's rail show. Only changed files fold while
//! work runs. Pull requests stay readable across short shell commands,
//! including checks on the PR itself. A click overrides the default.

use crate::motion::Toggle;
use std::time::Instant;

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

    /// Whether it shows on its own, with `busy` saying anything still runs.
    fn opens_by_itself(self, busy: bool) -> bool {
        match self {
            Self::MainCi
            | Self::Shared
            | Self::Plan
            | Self::PullRequests
            | Self::Subagents
            | Self::Shells
            | Self::Monitors
            | Self::Tasks
            | Self::Automations => true,
            #[cfg(feature = "reviews")]
            Self::Reviews => true,
            Self::Changed => !busy,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RailFolds {
    /// Each section nobody clicked, moving as the work starts and stops.
    auto: [Toggle; SECTIONS],
    /// Whether anything ran when [`Self::follow`] last looked; `None`
    /// before it first did.
    busy: Option<bool>,
    /// Whether a section lists what ended; it starts folded away.
    ended: [Toggle; SECTIONS],
    /// Each section the user opened or closed.
    sections: [Option<Toggle>; SECTIONS],
}

impl RailFolds {
    pub(crate) fn is_open(&self, section: RailSection, busy: bool) -> bool {
        self.sections[section.index()]
            .map_or_else(|| section.opens_by_itself(busy), |fold| fold.is_open())
    }

    /// How much of `section` shows at `now`, from 0 to 1.
    pub(crate) fn shown(&self, section: RailSection, busy: bool, now: Instant) -> f32 {
        match (self.sections[section.index()], self.busy) {
            (Some(fold), _) => fold.shown(now),
            (None, Some(_)) => self.auto[section.index()].shown(now),
            (None, None) => f32::from(u8::from(section.opens_by_itself(busy))),
        }
    }

    /// Notes whether anything runs at `now`, so the sections nobody clicked
    /// open and fold as a click would rather than in one frame. The first
    /// call sets them where they stand.
    pub(crate) fn follow(&mut self, busy: bool, now: Instant) {
        if self.busy == Some(busy) {
            return;
        }
        let first = self.busy.is_none();
        self.busy = Some(busy);
        for &section in RailSection::ALL {
            self.auto[section.index()].set(section.opens_by_itself(busy), now, first);
        }
    }

    pub(crate) fn toggle(&mut self, section: RailSection, busy: bool, now: Instant) {
        let open = self.is_open(section, busy);
        let mut fold = self.sections[section.index()].unwrap_or_else(|| {
            // A click mid-way through an automatic fold moves from there.
            let mut fold = self.auto[section.index()];
            if self.busy.is_none() || fold.is_open() != open {
                fold.set(open, now, true);
            }
            fold
        });
        fold.set(!open, now, false);
        self.sections[section.index()] = Some(fold);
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
            || self.auto.iter().any(|fold| fold.moving(now))
            || self.sections.iter().flatten().any(|fold| fold.moving(now))
    }
}

#[cfg(test)]
mod tests;
