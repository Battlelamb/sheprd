use super::*;
use crate::control::recommendations::Hint;

fn hint(key: &str, label: &str, step: Step) -> Hint {
    Hint {
        key: key.to_owned(),
        label: label.to_owned(),
        shortcut: None,
        step,
    }
}

fn with_pr(hints: Vec<Hint>) -> Recommendations {
    Recommendations {
        hints,
        passed: false,
        pending: false,
        pull_request: Some(7),
    }
}

struct Chat {
    auto: Autopilot,
    now: Instant,
}

impl Chat {
    fn new() -> Self {
        Self {
            auto: Autopilot::default(),
            now: Instant::now(),
        }
    }

    fn tick(&mut self, suggestions: &Recommendations, busy: bool) -> Option<Action> {
        self.auto.tick(Input {
            suggestions,
            busy,
            asking: false,
            composing: false,
            now: self.now,
        })
    }

    /// A turn runs and ends with `after` as the suggestions.
    fn turn(&mut self, after: &Recommendations) -> Option<Action> {
        self.tick(after, true);
        self.now += Duration::from_secs(1);
        self.tick(after, false)
    }
}

fn sent(action: Option<Action>) -> String {
    match action {
        Some(Action::Send { label, .. }) => label,
        other => panic!("expected a send, got {other:?}"),
    }
}

#[test]
fn on_by_default_only_with_a_pull_request() {
    let auto = Autopilot::default();
    assert!(auto.enabled(&with_pr(Vec::new())));
    assert!(!auto.enabled(&Recommendations::default()));
}

#[test]
fn a_resting_chat_is_not_woken() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    assert_eq!(chat.tick(&fix, false), None);
    assert_eq!(chat.auto.phase(), Phase::Watching);
}

#[test]
fn follows_suggestions_after_a_turn_until_ready() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    assert_eq!(sent(chat.turn(&fix)), "Fix CI");
    // Sent but not started: nothing more goes.
    assert_eq!(chat.tick(&fix, false), None);
    assert!(matches!(chat.auto.phase(), Phase::Working { .. }));

    let waiting = Recommendations {
        pending: true,
        ..with_pr(Vec::new())
    };
    assert_eq!(chat.turn(&waiting), None);
    assert_eq!(chat.auto.phase(), Phase::WaitingForChecks);

    let issues = with_pr(vec![hint("b", "Address 2 review issues", Step::Work)]);
    assert_eq!(sent(chat.tick(&issues, false)), "Address 2 review issues");

    let ready = with_pr(vec![hint("c", "Merge PR #7", Step::Merge)]);
    assert_eq!(
        chat.turn(&ready),
        Some(Action::Ready {
            pull_request: Some(7)
        })
    );
    // Announced once.
    assert_eq!(chat.tick(&ready, false), None);
    assert_eq!(chat.auto.steps(), 2);
}

#[test]
fn the_same_suggestion_after_settling_stops() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix failing tests", Step::Work)]);
    sent(chat.turn(&fix));
    assert_eq!(chat.turn(&fix), None);
    assert_eq!(chat.auto.phase(), Phase::Settling);
    chat.now += SETTLE;
    assert_eq!(chat.tick(&fix, false), None);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::NoProgress));
}

#[test]
fn stops_after_the_step_limit_until_the_person_writes() {
    let mut chat = Chat::new();
    for step in 0..MAX_STEPS {
        let fix = with_pr(vec![hint(&step.to_string(), "Fix CI", Step::Work)]);
        sent(chat.turn(&fix));
    }
    let more = with_pr(vec![hint("last", "Fix CI", Step::Work)]);
    assert_eq!(chat.turn(&more), None);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Limit));
    chat.auto.person_sent();
    assert_eq!(sent(chat.turn(&more)), "Fix CI");
}

#[test]
fn waits_while_asking_composing_or_off() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    chat.tick(&fix, true);
    let mut input = Input {
        suggestions: &fix,
        busy: false,
        asking: true,
        composing: false,
        now: chat.now,
    };
    assert_eq!(chat.auto.tick(input), None);
    input.asking = false;
    input.composing = true;
    assert_eq!(chat.auto.tick(input), None);
    chat.auto.set(false);
    input.composing = false;
    assert_eq!(chat.auto.tick(input), None);
    assert_eq!(chat.auto.phase(), Phase::Off);
}

#[test]
fn turning_on_acts_at_once_and_never_merges() {
    let mut chat = Chat::new();
    let open = Recommendations {
        hints: vec![
            hint("a", "Commit and open a PR", Step::Work),
            hint("b", "Review changes", Step::Work),
        ],
        ..Recommendations::default()
    };
    assert_eq!(chat.tick(&open, false), None);
    chat.auto.set(true);
    assert_eq!(sent(chat.tick(&open, false)), "Commit and open a PR");

    let merged = Recommendations {
        hints: vec![hint("c", "Clean up worktree", Step::Cleanup)],
        ..Recommendations::default()
    };
    assert_eq!(chat.turn(&merged), None);
    assert_eq!(chat.auto.phase(), Phase::Idle);
}
