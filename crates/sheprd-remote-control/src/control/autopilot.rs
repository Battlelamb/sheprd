//! Auto: a chat follows its own Next suggestions ([`super::recommendations`])
//! until its pull request is ready, so the person does not click "Fix CI",
//! "Fix failing tests" or "Address review issues" turn after turn.
//!
//! This is the decision only, with no clock or socket of its own: a client
//! feeds it what the chat and its checkout look like each tick and sends what
//! it returns. It acts only after a turn it saw end, so turning it on never
//! wakes a chat that was resting, and it never merges or removes a worktree:
//! a ready pull request is announced and left to the person.
use super::recommendations::{Recommendations, Step};
use std::time::{Duration, Instant};

/// Prompts Auto sends on its own before it hands back to the person.
pub const MAX_STEPS: u8 = 10;
/// How long the same suggestion may stay after a turn before Auto takes it
/// as no progress: pull request facts arrive a while after a push.
pub const SETTLE: Duration = Duration::from_secs(120);
/// How long a sent prompt may take to start a turn before Auto stops
/// waiting for it.
const START: Duration = Duration::from_secs(30);

/// Why Auto stopped on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// It sent [`MAX_STEPS`] prompts since the person last wrote.
    Limit,
    /// A turn left the same suggestion as before.
    NoProgress,
}

/// What Auto is doing, which the chat's band shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Off,
    /// On, waiting for a turn to end before acting.
    Watching,
    /// The agent works on the prompt Auto sent.
    Working {
        label: String,
    },
    /// The pull request's checks still run.
    WaitingForChecks,
    /// The same suggestion stayed; facts may still be arriving.
    Settling,
    /// The pull request is ready for the person to merge.
    Ready {
        pull_request: Option<u64>,
    },
    /// Nothing Auto can do: no suggestion left.
    Idle,
    Stopped(Stop),
}

/// What the client should do now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Send this suggestion's text as the next prompt.
    Send { key: String, label: String },
    /// Tell the person the pull request is ready.
    Ready { pull_request: Option<u64> },
}

/// What the chat looks like this tick.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    pub suggestions: &'a Recommendations,
    /// A turn runs, or a prompt waits in the queue.
    pub busy: bool,
    /// The agent asks a question or a permission and waits.
    pub asking: bool,
    /// The person has something in the composer.
    pub composing: bool,
    pub now: Instant,
}

/// One chat's Auto.
#[derive(Clone, Debug, Default)]
pub struct Autopilot {
    /// The person's own choice; unset follows whether a pull request exists.
    choice: Option<bool>,
    armed: bool,
    was_busy: bool,
    ended: Option<Instant>,
    sent: Option<(Instant, String)>,
    /// The label of the prompt Auto sent whose turn runs now.
    working: Option<String>,
    steps: u8,
    last: Option<String>,
    announced: Option<String>,
    stopped: Option<Stop>,
    phase: Option<Phase>,
}

impl Autopilot {
    /// Whether Auto is on for a chat whose suggestions are `suggestions`.
    pub fn enabled(&self, suggestions: &Recommendations) -> bool {
        self.choice.unwrap_or(suggestions.pull_request.is_some())
    }

    /// The person turned Auto on or off. On acts at once on an idle chat.
    pub fn set(&mut self, on: bool) {
        self.choice = Some(on);
        self.armed = on;
        self.stopped = None;
        self.steps = 0;
        self.last = None;
        self.sent = None;
        self.phase = Some(if on { Phase::Watching } else { Phase::Off });
    }

    /// The person sent a prompt themselves: the step count starts over.
    pub fn person_sent(&mut self) {
        self.steps = 0;
        self.last = None;
        self.stopped = None;
    }

    /// What the band shows, as of the last [`Self::tick`].
    pub fn phase(&self) -> Phase {
        self.phase.clone().unwrap_or(Phase::Off)
    }

    pub fn steps(&self) -> u8 {
        self.steps
    }

    /// Takes in this tick's state and returns what to do, if anything.
    pub fn tick(&mut self, input: Input<'_>) -> Option<Action> {
        let (phase, action) = self.decide(input);
        self.phase = Some(phase);
        action
    }

    fn decide(&mut self, input: Input<'_>) -> (Phase, Option<Action>) {
        if input.busy {
            if let Some((_, label)) = self.sent.take() {
                self.working = Some(label);
            }
        } else if self.was_busy {
            self.armed = true;
            self.ended = Some(input.now);
        }
        self.was_busy = input.busy;
        if !self.enabled(input.suggestions) {
            return (Phase::Off, None);
        }
        if let Some(stop) = self.stopped {
            return (Phase::Stopped(stop), None);
        }
        if input.busy {
            return match &self.working {
                Some(label) => (
                    Phase::Working {
                        label: label.clone(),
                    },
                    None,
                ),
                None => (Phase::Watching, None),
            };
        }
        self.working = None;
        if let Some((at, label)) = &self.sent {
            if input.now.duration_since(*at) < START {
                return (
                    Phase::Working {
                        label: label.clone(),
                    },
                    None,
                );
            }
            self.sent = None;
        }
        if !self.armed || input.asking || input.composing {
            return (Phase::Watching, None);
        }
        let suggestions = input.suggestions;
        if suggestions.pending {
            return (Phase::WaitingForChecks, None);
        }
        if let Some(hint) = suggestions
            .hints
            .iter()
            .find(|hint| hint.step == Step::Work)
        {
            if self.last.as_ref() == Some(&hint.key) {
                let settled = self
                    .ended
                    .is_none_or(|ended| input.now.duration_since(ended) >= SETTLE);
                if !settled {
                    return (Phase::Settling, None);
                }
                self.stopped = Some(Stop::NoProgress);
                return (Phase::Stopped(Stop::NoProgress), None);
            }
            if self.steps >= MAX_STEPS {
                self.stopped = Some(Stop::Limit);
                return (Phase::Stopped(Stop::Limit), None);
            }
            self.steps += 1;
            self.last = Some(hint.key.clone());
            self.sent = Some((input.now, hint.label.clone()));
            let label = hint.label.clone();
            return (
                Phase::Working {
                    label: label.clone(),
                },
                Some(Action::Send {
                    key: hint.key.clone(),
                    label,
                }),
            );
        }
        if let Some(hint) = suggestions
            .hints
            .iter()
            .find(|hint| hint.step == Step::Merge)
        {
            let pull_request = suggestions.pull_request;
            let phase = Phase::Ready { pull_request };
            if self.announced.as_ref() == Some(&hint.key) {
                return (phase, None);
            }
            self.announced = Some(hint.key.clone());
            return (phase, Some(Action::Ready { pull_request }));
        }
        (Phase::Idle, None)
    }
}

#[cfg(test)]
mod tests;
