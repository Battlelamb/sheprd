//! Auto: a chat follows its own Next suggestions ([`super::recommendations`])
//! until its pull request is ready, so the person does not click "Fix CI",
//! "Fix failing tests" or "Address review issues" turn after turn.
//!
//! This is the decision only, with no clock or socket of its own: a client
//! feeds it what the chat and its checkout look like each tick and does what
//! it returns. It acts only after a turn it saw end, or once the person
//! turned it on, so it never wakes a chat that was resting. It never merges
//! or removes a worktree: a ready pull request is announced, and Auto rests
//! until the person's next turn. A turn the person stopped pauses it.
use super::recommendations::{Recommendations, Step};
use std::time::{Duration, Instant};

/// Prompts Auto sends on its own before it hands back to the person.
pub const MAX_STEPS: u8 = 10;
/// How long the same suggestion may stay after a turn before Auto takes it
/// as no progress: pull request facts arrive a while after a push, and Auto
/// asks for them again every [`REFRESH`] meanwhile.
pub const SETTLE: Duration = Duration::from_secs(180);
/// How often Auto asks for fresh pull request facts while it settles.
pub const REFRESH: Duration = Duration::from_secs(30);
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
    /// The person stopped the turn.
    Cancelled,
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
    /// Send this suggestion's text as the next prompt, then report it with
    /// [`Autopilot::sent`].
    Send { key: String, label: String },
    /// Tell the person the pull request is ready.
    Ready { pull_request: Option<u64> },
    /// Ask for the pull request's facts again: a turn may have pushed.
    Refresh,
}

/// The newest prompt in the chat, from whichever device sent it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prompt<'a> {
    /// Stable for the prompt's life in the transcript.
    pub id: u64,
    pub text: &'a str,
    /// The person wrote it, rather than a guest they let in.
    pub person: bool,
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
    /// The latest turn ended because someone stopped it.
    pub cancelled: bool,
    pub prompt: Option<Prompt<'a>>,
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
    refreshed: Option<Instant>,
    sent: Option<(Instant, String)>,
    /// Texts Auto sent whose prompts the transcript has not shown yet.
    texts: Vec<String>,
    /// The newest prompt seen, once a tick saw the transcript.
    prompt: Option<Option<u64>>,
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

    /// Keeps `on` as the person's choice without starting over: asking for
    /// the state Auto is in leaves its steps and any stop alone.
    pub fn keep(&mut self, on: bool) {
        self.choice = Some(on);
    }

    /// The person sent a prompt: the step count starts over, and Auto acts
    /// again after that turn.
    pub fn person_sent(&mut self) {
        self.steps = 0;
        self.last = None;
        self.stopped = None;
    }

    /// The client sent `text` for the step [`Action::Send`] named.
    pub fn sent(&mut self, text: &str) {
        if self.texts.len() == 4 {
            self.texts.remove(0);
        }
        self.texts.push(text.to_owned());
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
        self.notice_prompt(input.prompt);
        let (phase, action) = self.decide(input);
        self.phase = Some(phase);
        action
    }

    /// A new prompt Auto did not send is the person's, from any device.
    fn notice_prompt(&mut self, prompt: Option<Prompt<'_>>) {
        let id = prompt.map(|prompt| prompt.id);
        let Some(seen) = self.prompt.replace(id) else {
            return;
        };
        let Some(prompt) = prompt.filter(|_| seen != id) else {
            return;
        };
        match self.texts.iter().position(|text| text == prompt.text) {
            Some(index) => {
                self.texts.remove(index);
            }
            // Only the person's own prompt starts the count over.
            None if prompt.person => self.person_sent(),
            None => {}
        }
    }

    fn decide(&mut self, input: Input<'_>) -> (Phase, Option<Action>) {
        let mut ended = false;
        if input.busy {
            if let Some((_, label)) = self.sent.take() {
                self.working = Some(label);
            }
        } else if self.was_busy {
            ended = true;
            self.ended = Some(input.now);
            self.refreshed = Some(input.now);
            if input.cancelled {
                self.armed = false;
                self.stopped = Some(Stop::Cancelled);
            } else {
                self.armed = true;
            }
        }
        self.was_busy = input.busy;
        if !self.enabled(input.suggestions) {
            return (Phase::Off, None);
        }
        // A turn may have pushed: facts are asked for again before acting.
        let refresh = ended.then_some(Action::Refresh);
        if let Some(stop) = self.stopped {
            return (Phase::Stopped(stop), refresh);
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
        let suggestions = input.suggestions;
        let merge = suggestions
            .hints
            .iter()
            .find(|hint| hint.step == Step::Merge);
        if !self.armed {
            // Resting after it announced: the band still says ready.
            let ready = merge.filter(|hint| self.announced.as_ref() == Some(&hint.key));
            return match ready {
                Some(_) => (
                    Phase::Ready {
                        pull_request: suggestions.pull_request,
                    },
                    refresh,
                ),
                None => (Phase::Watching, refresh),
            };
        }
        if refresh.is_some() {
            return (Phase::Settling, refresh);
        }
        if input.asking || input.composing {
            return (Phase::Watching, None);
        }
        if suggestions.pending {
            return (Phase::WaitingForChecks, None);
        }
        if let Some(hint) = suggestions
            .hints
            .iter()
            .find(|hint| hint.step == Step::Work)
        {
            if self.last.as_ref() == Some(&hint.key) {
                let since = |at: Option<Instant>| at.map(|at| input.now.duration_since(at));
                if since(self.ended).is_some_and(|wait| wait < SETTLE) {
                    let due = since(self.refreshed).is_none_or(|wait| wait >= REFRESH);
                    if due {
                        self.refreshed = Some(input.now);
                    }
                    return (Phase::Settling, due.then_some(Action::Refresh));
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
        if let Some(hint) = merge {
            // Ready: Auto rests until the person's next turn ends.
            self.armed = false;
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
