//! What changed on a watched pull request between two looks at it: a pure
//! diff of [`Snapshot`]s into [`Event`]s, so the rules are tested without
//! GitHub.
//!
//! Nothing GitHub's users wrote reaches an event: check names, logins, and
//! states are read into fixed words (`&'static str`) and counts, and the
//! only links kept are the watched repository's own, made of numbers
//! ([`super::inert`]). Whoever writes a workflow or comments on a pull
//! request cannot word the agent's prompt.

use sheprd_chat_protocol::RailTone;

/// Where a pull request stood when GitHub was last asked.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Snapshot {
    pub state: State,
    /// The commit its branch points at.
    pub head: String,
    /// GitHub says the branch conflicts with its base.
    pub conflicting: bool,
    /// `APPROVED`, `CHANGES_REQUESTED`, or `REVIEW_REQUIRED`.
    pub decision: Option<String>,
    pub reviews: Counted,
    pub comments: Counted,
    /// The latest review threads, for replies on code lines.
    pub threads: Vec<Thread>,
    /// The checks of the head commit.
    pub checks: Vec<Check>,
    /// Whether `checks` holds every one: false when there were more pages
    /// than a look reads, so the checks are never taken as done.
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum State {
    #[default]
    Open,
    Closed,
    Merged,
}

/// How many reviews or comments there are, with the latest described,
/// oldest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counted {
    pub total: u64,
    /// The latest few, such as `a person (approved)`, or `None` for the
    /// watching account's own.
    pub latest: Vec<Option<&'static str>>,
}

/// A review thread on code lines.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Thread {
    /// GitHub's id for it.
    pub id: String,
    pub comments: u64,
    /// Whether its last comment is someone else's than the watcher's.
    pub last_by_other: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Check {
    /// GitHub's id for this run of it, or a status's context.
    pub id: String,
    pub outcome: Outcome,
    /// Its log, when it is one of the watched repository's runs.
    pub url: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Pending,
    /// Passed, or neutral or skipped, which block nothing.
    Passed,
    /// How it failed: `failed`, `timed out`, and the like.
    Failed(&'static str),
}

/// One thing worth telling the agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Event {
    CheckFailed {
        how: &'static str,
        url: Option<String>,
    },
    CheckPassed {
        url: Option<String>,
    },
    /// Every check of `head` has ended.
    ChecksDone {
        head: String,
        total: usize,
        failed: usize,
    },
    Decision(&'static str),
    /// New reviews, each described.
    Reviews(Vec<&'static str>),
    /// New comments, each by whom.
    Comments(Vec<&'static str>),
    /// New comments on code lines by others.
    Replies(u64),
    Conflicts,
    Merged,
    Closed,
}

impl Event {
    /// Whether it is one check's news, which an update may sum up.
    pub(crate) fn of_a_check(&self) -> bool {
        matches!(self, Self::CheckFailed { .. } | Self::CheckPassed { .. })
    }

    /// Whether it wakes the agent by itself; a passing check only counts
    /// toward the summary unless the watch asked for each.
    pub(crate) fn wakes(&self, each: bool) -> bool {
        each || !matches!(self, Self::CheckPassed { .. })
    }

    /// Whether it is sent at once with whatever else waits, rather than
    /// after a moment that gathers others that come with it.
    pub(crate) fn urgent(&self) -> bool {
        matches!(self, Self::ChecksDone { .. } | Self::Merged | Self::Closed)
    }

    /// The line the agent reads for it.
    pub(crate) fn line(&self) -> String {
        let link = |url: &Option<String>| {
            url.as_deref()
                .map(|url| format!(" Log: {url}"))
                .unwrap_or_default()
        };
        match self {
            Self::CheckFailed { how, url } => format!("A check {how}.{}", link(url)),
            Self::CheckPassed { url } => format!("A check passed.{}", link(url)),
            Self::ChecksDone {
                head,
                total,
                failed,
            } => {
                let short: String = head.chars().take(7).collect();
                if *failed == 0 {
                    format!("All {total} checks on {short} passed.")
                } else {
                    format!("All {total} checks on {short} finished: {failed} failed.")
                }
            }
            Self::Decision(decision) => format!("Review decision is now {decision}."),
            Self::Reviews(by) => format!("New review from {}.", people(by)),
            Self::Comments(by) => format!("New comment from {}.", people(by)),
            Self::Replies(1) => "A new comment on its code lines.".to_owned(),
            Self::Replies(count) => format!("{count} new comments on its code lines."),
            Self::Conflicts => "It now conflicts with its base branch.".to_owned(),
            Self::Merged => "It was merged; Sheprd stopped watching it.".to_owned(),
            Self::Closed => "It was closed; Sheprd stopped watching it.".to_owned(),
        }
    }
}

fn people(by: &[&str]) -> String {
    let mut names: Vec<String> = by.iter().take(5).map(|who| (*who).to_owned()).collect();
    if by.len() > names.len() {
        names.push(format!("{} more", by.len() - names.len()));
    }
    names.join(", ")
}

/// What one watch knows of its pull request.
#[derive(Debug, Default)]
pub(crate) struct Tracker {
    last: Option<Snapshot>,
    /// The head whose checks were summed up, so it is summed up once.
    summarized: Option<String>,
    /// The head seen with every check ended once; summed up when the next
    /// look agrees, as a workflow may start only after another ends.
    settling: Option<String>,
}

impl Tracker {
    /// The last snapshot, if GitHub answered once.
    pub(crate) fn last(&self) -> Option<&Snapshot> {
        self.last.as_ref()
    }

    /// Whether its checks just ended and the next look sums them up.
    pub(crate) fn settling(&self) -> bool {
        self.settling.is_some()
    }

    /// What changed since the last look. The first look only learns where
    /// the pull request stands.
    pub(crate) fn observe(&mut self, new: Snapshot) -> Vec<Event> {
        let done = done(&new);
        let Some(old) = self.last.take() else {
            if done {
                self.summarized = Some(new.head.clone());
            }
            self.last = Some(new);
            return Vec::new();
        };
        let mut events = Vec::new();
        // A status keeps its context's id on every commit: a new head's
        // checks are all news.
        let same_head = old.head == new.head;
        for check in &new.checks {
            let before = old
                .checks
                .iter()
                .filter(|_| same_head)
                .find(|known| known.id == check.id)
                .map(|known| &known.outcome);
            match &check.outcome {
                Outcome::Failed(how) if !matches!(before, Some(Outcome::Failed(_))) => {
                    events.push(Event::CheckFailed {
                        how,
                        url: check.url.clone(),
                    });
                }
                Outcome::Passed if before != Some(&Outcome::Passed) => {
                    events.push(Event::CheckPassed {
                        url: check.url.clone(),
                    });
                }
                _ => {}
            }
        }
        self.sum_up(&new, done, &mut events);
        if new.decision != old.decision {
            match new.decision.as_deref() {
                Some("APPROVED") => events.push(Event::Decision("approved")),
                Some("CHANGES_REQUESTED") => events.push(Event::Decision("changes requested")),
                _ => {}
            }
        }
        let reviews = fresh(&old.reviews, &new.reviews);
        if !reviews.is_empty() {
            events.push(Event::Reviews(reviews));
        }
        let comments = fresh(&old.comments, &new.comments);
        if !comments.is_empty() {
            events.push(Event::Comments(comments));
        }
        let replies = replies(&old.threads, &new.threads);
        if replies > 0 {
            events.push(Event::Replies(replies));
        }
        if new.conflicting && !old.conflicting {
            events.push(Event::Conflicts);
        }
        match (old.state, new.state) {
            (State::Merged, _) | (_, State::Open) => {}
            (_, State::Merged) => events.push(Event::Merged),
            (State::Open, State::Closed) => events.push(Event::Closed),
            (State::Closed, State::Closed) => {}
        }
        self.last = Some(new);
        events
    }

    /// Sums up the checks of `new`'s head once they ended on two looks.
    fn sum_up(&mut self, new: &Snapshot, done: bool, events: &mut Vec<Event>) {
        if !done {
            // A rerun is summed up again once it ends.
            if self.summarized.as_deref() == Some(new.head.as_str()) {
                self.summarized = None;
            }
            self.settling = None;
        } else if self.summarized.as_deref() != Some(new.head.as_str()) {
            if self.settling.as_deref() == Some(new.head.as_str()) {
                self.summarized = Some(new.head.clone());
                self.settling = None;
                events.push(Event::ChecksDone {
                    head: new.head.clone(),
                    total: new.checks.len(),
                    failed: new
                        .checks
                        .iter()
                        .filter(|check| matches!(check.outcome, Outcome::Failed(_)))
                        .count(),
                });
            } else {
                self.settling = Some(new.head.clone());
            }
        }
    }
}

/// Whether there are checks, all of them read, and none still runs.
fn done(snapshot: &Snapshot) -> bool {
    snapshot.complete
        && !snapshot.checks.is_empty()
        && snapshot
            .checks
            .iter()
            .all(|check| check.outcome != Outcome::Pending)
}

/// What `new` counts beyond `old`, other than the watcher's own.
fn fresh(old: &Counted, new: &Counted) -> Vec<&'static str> {
    let added = new.total.saturating_sub(old.total);
    let added = usize::try_from(added).unwrap_or(usize::MAX);
    let start = new.latest.len().saturating_sub(added);
    new.latest[start..].iter().flatten().copied().collect()
}

/// Comments on code lines added since `old` to threads whose last comment
/// is someone else's. A thread `old` did not know only counts when it
/// already had threads to compare with, so a first look adds none.
fn replies(old: &[Thread], new: &[Thread]) -> u64 {
    new.iter()
        .filter(|thread| thread.last_by_other)
        .map(|thread| {
            let before = old
                .iter()
                .find(|known| known.id == thread.id)
                .map_or(0, |known| known.comments);
            thread.comments.saturating_sub(before)
        })
        .sum()
}

/// How the rail sums up `snapshot`, and its tone.
pub(crate) fn status(snapshot: &Snapshot) -> (String, RailTone) {
    match snapshot.state {
        State::Merged => return ("merged".to_owned(), RailTone::Success),
        State::Closed => return ("closed".to_owned(), RailTone::Muted),
        State::Open => {}
    }
    let total = snapshot.checks.len();
    let failed = snapshot
        .checks
        .iter()
        .filter(|check| matches!(check.outcome, Outcome::Failed(_)))
        .count();
    let pending = snapshot
        .checks
        .iter()
        .filter(|check| check.outcome == Outcome::Pending)
        .count();
    let tone = if failed > 0 || snapshot.conflicting {
        RailTone::Danger
    } else if done(snapshot) {
        RailTone::Success
    } else {
        RailTone::Accent
    };
    let more = if snapshot.complete { "" } else { "+" };
    let mut text = if total == 0 {
        "waiting for checks".to_owned()
    } else if pending > 0 {
        format!("{pending} of {total}{more} checks running")
    } else if failed > 0 {
        format!("{failed} of {total}{more} checks failed")
    } else {
        format!("{total}{more} checks passed")
    };
    if failed > 0 && pending > 0 {
        text.push_str(&format!(", {failed} failed"));
    }
    if snapshot.conflicting {
        text.push_str(", conflicts");
    }
    (text, tone)
}
