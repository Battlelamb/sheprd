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
    /// Each prompt, and whether the person wrote it.
    prompts: Vec<(String, bool)>,
    cancelled: bool,
}

impl Chat {
    /// A chat whose Auto someone turned on, before any turn ended.
    fn new() -> Self {
        let mut auto = Autopilot::default();
        auto.choose(true, true);
        Self {
            auto,
            now: Instant::now(),
            prompts: Vec::new(),
            cancelled: false,
        }
    }

    fn tick(&mut self, suggestions: &Recommendations, busy: bool) -> Option<Action> {
        let prompt = self.prompts.last().map(|(_, person)| Prompt {
            id: self.prompts.len() as u64,
            person: *person,
        });
        let action = self.auto.tick(Input {
            suggestions,
            busy,
            asking: false,
            composing: false,
            cancelled: self.cancelled,
            prompt,
            now: self.now,
        });
        // The client sends what it is told to, as the chat would show it.
        if let Some(Action::Send { label, .. }) = &action {
            self.prompts.push((label.clone(), false));
        }
        action
    }

    /// A turn runs and ends with `after` as the suggestions; Auto first
    /// asks for fresh facts, then acts on the next tick.
    fn turn(&mut self, after: &Recommendations) -> Option<Action> {
        self.tick(after, true);
        self.now += Duration::from_secs(1);
        assert_eq!(self.tick(after, false), Some(Action::Refresh));
        self.now += Duration::from_secs(1);
        self.tick(after, false)
    }

    /// The person sends `text` from any device.
    fn person(&mut self, text: &str) {
        self.prompts.push((text.to_owned(), true));
    }

    /// A guest the person let in sends `text`.
    fn guest(&mut self, text: &str) {
        self.prompts.push((text.to_owned(), false));
    }
}

fn sent(action: Option<Action>) -> String {
    match action {
        Some(Action::Send { label, .. }) => label,
        other => panic!("expected a send, got {other:?}"),
    }
}

#[test]
fn off_until_turned_on_even_with_a_pull_request() {
    let mut auto = Autopilot::default();
    assert!(!auto.enabled());
    // A chat with a pull request and work to do stays untouched.
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    let input = |busy| Input {
        suggestions: &fix,
        busy,
        asking: false,
        composing: false,
        cancelled: false,
        prompt: None,
        now: Instant::now(),
    };
    assert_eq!(auto.tick(input(true)), None);
    assert_eq!(auto.tick(input(false)), None);
    assert_eq!(auto.phase(), Phase::Off);
    auto.set(true);
    assert!(auto.enabled());
    auto.choose(false, true);
    assert!(!auto.enabled());
}

#[test]
fn a_resting_chat_is_not_woken() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    assert_eq!(chat.tick(&fix, false), None);
    assert_eq!(chat.auto.phase(), Phase::Watching);
}

#[test]
fn follows_suggestions_after_a_turn_until_ready_then_rests() {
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
    assert_eq!(chat.auto.steps(), 2);

    // Ready, it rests: new work waits for the person's next turn, even
    // when a script asks again for Auto on.
    let review = with_pr(vec![hint("d", "Address review feedback", Step::Work)]);
    chat.auto.choose(true, true);
    assert_eq!(chat.tick(&review, false), None);
    chat.person("Look at the new review");
    assert_eq!(sent(chat.turn(&review)), "Address review feedback");
}

#[test]
fn stopping_a_turn_pauses_auto_until_the_person_writes() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    sent(chat.turn(&fix));
    chat.cancelled = true;
    chat.tick(&fix, true);
    assert_eq!(chat.tick(&fix, false), Some(Action::Refresh));
    assert_eq!(chat.tick(&fix, false), None);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Cancelled));

    chat.cancelled = false;
    chat.person("Carry on");
    let other = with_pr(vec![hint("b", "Fix CI", Step::Work)]);
    assert_eq!(sent(chat.turn(&other)), "Fix CI");
}

#[test]
fn the_same_suggestion_asks_for_facts_then_stops() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix failing tests", Step::Work)]);
    sent(chat.turn(&fix));
    assert_eq!(chat.turn(&fix), None);
    assert_eq!(chat.auto.phase(), Phase::Settling);
    chat.now += REFRESH;
    assert_eq!(chat.tick(&fix, false), Some(Action::Refresh));
    assert_eq!(chat.tick(&fix, false), None);
    chat.now += SETTLE;
    assert_eq!(chat.tick(&fix, false), None);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::NoProgress));
}

#[test]
fn a_prompt_from_any_device_restarts_after_the_limit() {
    let mut chat = Chat::new();
    for step in 0..MAX_STEPS {
        let fix = with_pr(vec![hint(&step.to_string(), "Fix CI", Step::Work)]);
        sent(chat.turn(&fix));
    }
    let more = with_pr(vec![hint("last", "Fix CI", Step::Work)]);
    assert_eq!(chat.turn(&more), None);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Limit));
    // Auto's own prompts never counted as the person's.
    assert_eq!(chat.auto.steps(), MAX_STEPS);
    chat.person("Fix CI");
    assert_eq!(sent(chat.turn(&more)), "Fix CI");
}

#[test]
fn waits_while_asking_composing_or_off() {
    let mut chat = Chat::new();
    let fix = with_pr(vec![hint("a", "Fix CI", Step::Work)]);
    chat.tick(&fix, true);
    chat.tick(&fix, false);
    let mut input = Input {
        suggestions: &fix,
        busy: false,
        asking: true,
        composing: false,
        cancelled: false,
        prompt: None,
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

#[test]
fn a_guests_prompt_or_a_script_does_not_restart_auto() {
    let mut chat = Chat::new();
    for step in 0..MAX_STEPS {
        let fix = with_pr(vec![hint(&step.to_string(), "Fix CI", Step::Work)]);
        sent(chat.turn(&fix));
    }
    let more = with_pr(vec![hint("last", "Fix CI", Step::Work)]);
    chat.turn(&more);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Limit));
    chat.guest("Keep going");
    chat.turn(&more);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Limit));
    // A script turning it off and on keeps the limit.
    chat.auto.choose(false, true);
    chat.auto.choose(true, false);
    chat.tick(&more, false);
    assert_eq!(chat.auto.phase(), Phase::Stopped(Stop::Limit));
    assert_eq!(chat.auto.steps(), MAX_STEPS);
    // The person's choice in the band starts over.
    chat.auto.set(true);
    assert_eq!(sent(chat.tick(&more, false)), "Fix CI");
}
