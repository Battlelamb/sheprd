//! What changed on a watched pull request between two looks at it: a pure
//! diff of [`Snapshot`]s into [`Event`]s, so the rules are tested without
//! GitHub.

use sheprd_chat_protocol::{RailTone, excerpt::one_line};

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
    /// The checks of the head commit.
    pub checks: Vec<Check>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum State {
    #[default]
    Open,
    Closed,
    Merged,
}

/// How many reviews or comments there are, with the authors of the latest,
/// oldest first, other than the account that watches.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Counted {
    pub total: u64,
    /// The latest few: who, and for a review its state, `None` for the
    /// watching account's own.
    pub latest: Vec<Option<String>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Check {
    pub name: String,
    pub outcome: Outcome,
    /// Where its details or log are.
    pub url: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Pending,
    /// Passed, or neutral or skipped, which block nothing.
    Passed,
    /// Failed, timed out, cancelled, or needs action, as GitHub names it.
    Failed(String),
}

/// One thing worth telling the agent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Event {
    CheckFailed {
        name: String,
        conclusion: String,
        url: Option<String>,
    },
    CheckPassed {
        name: String,
    },
    /// Every check of `head` has ended.
    ChecksDone {
        head: String,
        total: usize,
        failed: Vec<String>,
    },
    Decision(String),
    /// New reviews, each by whom and how.
    Reviews(Vec<String>),
    /// New comments, by whom.
    Comments(Vec<String>),
    Conflicts,
    Merged,
    Closed,
}

impl Event {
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

    /// The line the agent reads for it. Names come from GitHub and from
    /// whoever wrote the workflow, so each is cut to one short line.
    pub(crate) fn line(&self) -> String {
        match self {
            Self::CheckFailed {
                name,
                conclusion,
                url,
            } => {
                let how = match conclusion.as_str() {
                    "FAILURE" => "failed".to_owned(),
                    "TIMED_OUT" => "timed out".to_owned(),
                    "CANCELLED" => "was cancelled".to_owned(),
                    "ACTION_REQUIRED" => "needs action".to_owned(),
                    "STARTUP_FAILURE" => "failed to start".to_owned(),
                    "ERROR" => "errored".to_owned(),
                    other => format!("ended as {}", one_line(&other.to_lowercase(), 40)),
                };
                let mut line = format!("Check \"{}\" {how}.", one_line(name, 120));
                if let Some(url) = url.as_deref().filter(|url| url.starts_with("https://")) {
                    line.push_str(&format!(" Details: {}", one_line(url, 300)));
                }
                line
            }
            Self::CheckPassed { name } => format!("Check \"{}\" passed.", one_line(name, 120)),
            Self::ChecksDone {
                head,
                total,
                failed,
            } => {
                let short: String = head.chars().take(7).collect();
                if failed.is_empty() {
                    format!("All {total} checks on {short} passed.")
                } else {
                    let names: Vec<String> = failed
                        .iter()
                        .take(10)
                        .map(|name| format!("\"{}\"", one_line(name, 80)))
                        .collect();
                    format!(
                        "All {total} checks on {short} finished: {} failed ({}).",
                        failed.len(),
                        names.join(", ")
                    )
                }
            }
            Self::Decision(decision) => format!(
                "Review decision is now {}.",
                one_line(&decision.to_lowercase().replace('_', " "), 40)
            ),
            Self::Reviews(by) => format!("New review: {}.", people(by)),
            Self::Comments(by) => format!("New comment from {}.", people(by)),
            Self::Conflicts => "It now conflicts with its base branch.".to_owned(),
            Self::Merged => "It was merged; Sheprd stopped watching it.".to_owned(),
            Self::Closed => "It was closed; Sheprd stopped watching it.".to_owned(),
        }
    }
}

fn people(by: &[String]) -> String {
    let mut names: Vec<String> = by.iter().take(5).map(|who| one_line(who, 60)).collect();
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
        let done = done(&new.checks);
        let Some(old) = self.last.take() else {
            if done {
                self.summarized = Some(new.head.clone());
            }
            self.last = Some(new);
            return Vec::new();
        };
        let mut events = Vec::new();
        let same_head = old.head == new.head;
        for check in &new.checks {
            let before = same_head
                .then(|| old.checks.iter().find(|known| known.name == check.name))
                .flatten()
                .map(|known| &known.outcome);
            match &check.outcome {
                Outcome::Failed(conclusion) if !matches!(before, Some(Outcome::Failed(_))) => {
                    events.push(Event::CheckFailed {
                        name: check.name.clone(),
                        conclusion: conclusion.clone(),
                        url: check.url.clone(),
                    });
                }
                Outcome::Passed if before != Some(&Outcome::Passed) => {
                    events.push(Event::CheckPassed {
                        name: check.name.clone(),
                    });
                }
                _ => {}
            }
        }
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
                        .map(|check| check.name.clone())
                        .collect(),
                });
            } else {
                self.settling = Some(new.head.clone());
            }
        }
        if new.decision != old.decision
            && let Some(decision) = new
                .decision
                .as_ref()
                .filter(|decision| matches!(decision.as_str(), "APPROVED" | "CHANGES_REQUESTED"))
        {
            events.push(Event::Decision(decision.clone()));
        }
        let reviews = fresh(&old.reviews, &new.reviews);
        if !reviews.is_empty() {
            events.push(Event::Reviews(reviews));
        }
        let comments = fresh(&old.comments, &new.comments);
        if !comments.is_empty() {
            events.push(Event::Comments(comments));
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
}

/// Whether there are checks and none still runs.
fn done(checks: &[Check]) -> bool {
    !checks.is_empty() && checks.iter().all(|check| check.outcome != Outcome::Pending)
}

/// The authors of what `new` counts beyond `old`, other than the watcher.
fn fresh(old: &Counted, new: &Counted) -> Vec<String> {
    let added = new.total.saturating_sub(old.total);
    let added = usize::try_from(added).unwrap_or(usize::MAX);
    let start = new.latest.len().saturating_sub(added);
    new.latest[start..].iter().flatten().cloned().collect()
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
    } else if total > 0 && pending == 0 {
        RailTone::Success
    } else {
        RailTone::Accent
    };
    let mut text = if total == 0 {
        "waiting for checks".to_owned()
    } else if pending > 0 {
        format!("{pending} of {total} checks running")
    } else if failed > 0 {
        format!("{failed} of {total} checks failed")
    } else {
        format!("{total} checks passed")
    };
    if failed > 0 && pending > 0 {
        text.push_str(&format!(", {failed} failed"));
    }
    if snapshot.conflicting {
        text.push_str(", conflicts");
    }
    (text, tone)
}
