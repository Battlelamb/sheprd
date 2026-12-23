//! What the rail says of a pull request before anything else: the one line
//! that sums it up, and the counts under it.

use crate::{
    i18n::fl,
    notifications::safe_text,
    pr_actions::reviewers::{Reviewer, Verdict as Stand},
    pull_request::{MergeState, Outcome, PullRequest, ReviewDecision, State},
};

/// The checks that count, by how they ended. Skipped ones do not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Checks {
    pub(super) failed: usize,
    pub(super) passed: usize,
    pub(super) running: usize,
}

impl Checks {
    pub(super) fn of(pr: &PullRequest) -> Self {
        let mut checks = Self::default();
        for (_, outcome) in pr.check_list() {
            match outcome {
                Outcome::Failed => checks.failed += 1,
                Outcome::Passed => checks.passed += 1,
                Outcome::Pending => checks.running += 1,
                Outcome::Skipped => {}
            }
        }
        checks
    }

    pub(super) fn total(self) -> usize {
        self.failed + self.passed + self.running
    }
}

/// Where a pull request stands, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Merged,
    Closed,
    Queued,
    /// This many things need a fix: each failed check, requested changes,
    /// and a branch that conflicts with or is behind its base.
    Fix(usize),
    Running,
    Draft,
    Ready,
    Review,
    /// Unresolved conversations hold it.
    Conversations(u64),
    Blocked,
    /// GitHub has not said yet.
    Checking,
}

impl Verdict {
    pub(super) fn of(pr: &PullRequest, reviewers: &[Reviewer]) -> Self {
        match pr.state {
            State::Merged => return Self::Merged,
            State::Closed => return Self::Closed,
            State::Open | State::Unknown => {}
        }
        if pr.is_in_merge_queue {
            return Self::Queued;
        }
        let checks = Checks::of(pr);
        let fixes = checks.failed
            + usize::from(changes_requested(pr, reviewers))
            + usize::from(base_trouble(pr).is_some());
        if fixes > 0 {
            return Self::Fix(fixes);
        }
        if checks.running > 0 {
            return Self::Running;
        }
        if pr.is_draft {
            return Self::Draft;
        }
        if crate::chat::rail_merge::ready(pr) {
            return Self::Ready;
        }
        if pr.review_decision == ReviewDecision::ReviewRequired {
            return Self::Review;
        }
        match pr.merge_state_status {
            MergeState::Blocked if pr.review_threads_unresolved > 0 => {
                Self::Conversations(pr.review_threads_unresolved)
            }
            MergeState::Blocked => Self::Blocked,
            _ => Self::Checking,
        }
    }

    pub(super) fn headline(self) -> String {
        match self {
            Self::Merged => fl!("chat-rail-verdict-merged"),
            Self::Closed => fl!("chat-rail-verdict-closed"),
            Self::Queued => fl!("chat-rail-verdict-queued"),
            Self::Fix(count) => fl!("chat-rail-verdict-fix", count = count),
            Self::Running => fl!("chat-rail-verdict-running"),
            Self::Draft => fl!("chat-rail-merge-why-draft"),
            Self::Ready => fl!("chat-rail-verdict-ready"),
            Self::Review => fl!("chat-rail-verdict-review"),
            Self::Conversations(count) => {
                fl!("chat-rail-verdict-conversations", count = count)
            }
            Self::Blocked => fl!("chat-rail-merge-why-blocked"),
            Self::Checking => fl!("chat-rail-merge-why-unknown"),
        }
    }
}

/// Whether someone asks for changes. GitHub gives no overall decision where
/// reviews are optional, so a reviewer's own word counts too.
pub(super) fn changes_requested(pr: &PullRequest, reviewers: &[Reviewer]) -> bool {
    pr.review_decision == ReviewDecision::ChangesRequested
        || reviewers
            .iter()
            .any(|reviewer| reviewer.verdict == Stand::ChangesRequested)
}

/// How the branch stands wrong with its base, in words, if it does.
pub(super) fn base_trouble(pr: &PullRequest) -> Option<String> {
    let base = safe_text(&pr.base_ref_name, 64);
    match pr.merge_state_status {
        MergeState::Dirty => Some(fl!("chat-rail-merge-why-conflicts", base = base)),
        MergeState::Behind => Some(fl!("chat-rail-merge-why-behind", base = base)),
        _ => None,
    }
}

/// The counts under the headline.
pub(super) fn detail(pr: &PullRequest, verdict: Verdict, reviewers: &[Reviewer]) -> Option<String> {
    let checks = Checks::of(pr);
    let mut parts = Vec::new();
    match verdict {
        Verdict::Merged | Verdict::Closed => return None,
        Verdict::Fix(_) => {
            if checks.failed > 0 {
                parts.push(fl!("chat-rail-merge-why-failed", count = checks.failed));
            }
            if changes_requested(pr, reviewers) {
                parts.push(fl!("chat-rail-verdict-changes"));
            }
            parts.extend(base_trouble(pr));
            if pr.is_draft {
                parts.push(fl!("chat-rail-merge-why-draft"));
            }
        }
        Verdict::Running => {
            parts.push(fl!(
                "chat-rail-checks-passed",
                passed = checks.passed,
                total = checks.total()
            ));
            if pr.is_draft {
                parts.push(fl!("chat-rail-merge-why-draft"));
            }
        }
        _ => {
            if checks.passed > 0 {
                parts.push(fl!("chat-rail-verdict-passed", count = checks.passed));
            }
            let approvals = reviewers
                .iter()
                .filter(|reviewer| reviewer.verdict == Stand::Approved)
                .count();
            if approvals > 0 {
                parts.push(fl!("chat-rail-verdict-approvals", count = approvals));
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}
