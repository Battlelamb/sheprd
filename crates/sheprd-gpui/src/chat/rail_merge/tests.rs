use crate::chat::rail_merge::*;
use crate::pull_request::{MergeMethod, MergeState, State, ci_fixture, fixture, green_fixture};

impl RailMerge {
    pub(crate) fn seed_cli_profile(&mut self, profile: crate::github::Profile) {
        self.cli_profile = Some(profile);
    }

    pub(crate) fn seed_denied_merge(&mut self, pr: &PullRequest) {
        self.actions.set_denied_merge(Target::try_from(pr).unwrap());
    }
}

#[test]
fn only_an_open_clean_pull_request_with_passing_checks_is_ready() {
    let mut failing = ci_fixture().unwrap();
    failing.merge_state_status = MergeState::Clean;
    assert!(!ready(&failing), "a failed check holds it back");
    let mut pr = green_fixture().unwrap();
    assert!(ready(&pr));
    pr.is_draft = true;
    assert!(!ready(&pr));
    pr.is_draft = false;
    pr.merge_state_status = MergeState::Dirty;
    assert!(!ready(&pr));
    pr.merge_state_status = MergeState::Clean;
    pr.state = State::Merged;
    assert!(!ready(&pr));
}

#[test]
fn a_merge_uses_the_queue_or_the_first_allowed_method() {
    let mut pr = fixture().unwrap();
    pr.merge_methods = vec![MergeMethod::Squash, MergeMethod::Merge];
    assert_eq!(merge_action(&pr), Some(Action::Merge(MergeMethod::Squash)));
    pr.merge_queue = true;
    assert_eq!(merge_action(&pr), Some(Action::Land(Landing::Queue)));
    pr.merge_queue = false;
    pr.merge_methods.clear();
    assert_eq!(merge_action(&pr), None);
}

#[test]
fn a_first_click_arms_only_that_button_for_that_pull_request_and_head() {
    let pr = green_fixture().unwrap();
    let mut merge = RailMerge::default();
    let now = Instant::now();
    let url = pr.url.clone();
    let armed = Armed {
        pane: "w1:p1",
        button: "rail-btn-ship-0-0",
        url: &url,
    };
    let head = pr.head_ref_oid.clone();
    assert_eq!(merge.button(armed, Some(&pr), now), MergeButton::Ready);
    assert_eq!(merge.button(armed, None, now), MergeButton::Blocked);
    merge.arm(armed, &head, now);
    assert_eq!(merge.button(armed, Some(&pr), now), MergeButton::Confirm);

    // Another chat, another button, or the same place re-sent with another
    // pull request is not armed.
    for other in [
        Armed {
            pane: "w1:p2",
            ..armed
        },
        Armed {
            button: "rail-btn-ship-0-1",
            ..armed
        },
        Armed {
            url: "https://github.com/example/project/pull/9",
            ..armed
        },
    ] {
        assert_eq!(merge.button(other, Some(&pr), now), MergeButton::Ready);
    }
    // A branch that moved needs a new first click.
    let mut moved = pr.clone();
    moved.head_ref_oid = "f".repeat(40);
    assert_eq!(merge.button(armed, Some(&moved), now), MergeButton::Ready);
    assert!(!merge.take_confirmed(armed, &moved.head_ref_oid, now));

    // It lapses, and a confirmation is used once.
    merge.arm(armed, &head, now);
    assert_eq!(
        merge.button(armed, Some(&pr), now + CONFIRM_FOR),
        MergeButton::Ready
    );
    assert!(!merge.take_confirmed(armed, &head, now + CONFIRM_FOR));
    merge.arm(armed, &head, now);
    let swapped = Armed {
        url: "https://github.com/example/project/pull/9",
        ..armed
    };
    assert!(!merge.take_confirmed(swapped, &head, now));
    merge.arm(armed, &head, now);
    assert!(merge.take_confirmed(armed, &head, now));
    assert!(!merge.take_confirmed(armed, &head, now));
}

#[test]
fn a_send_button_shows_its_prompt_until_sent_or_cancelled() {
    let mut confirm = RailMerge::default();
    assert_eq!(confirm.send_armed("w1:p1"), None);
    confirm.toggle_send("w1:p1", "rail-btn-ship-0-2");
    assert_eq!(confirm.send_armed("w1:p1"), Some("rail-btn-ship-0-2"));
    assert_eq!(confirm.send_armed("w1:p2"), None, "only in its own chat");
    confirm.toggle_send("w1:p1", "rail-btn-ship-0-3");
    assert_eq!(
        confirm.send_armed("w1:p1"),
        Some("rail-btn-ship-0-3"),
        "one at a time"
    );
    confirm.toggle_send("w1:p1", "rail-btn-ship-0-3");
    assert_eq!(confirm.send_armed("w1:p1"), None, "a second click hides it");
    confirm.toggle_send("w1:p1", "rail-btn-ship-0-3");
    confirm.clear_send();
    assert_eq!(confirm.send_armed("w1:p1"), None);
}

#[test]
fn a_second_merge_while_one_runs_changes_nothing() {
    let token = || {
        ServerToken::github(std::sync::Arc::new(secrecy::SecretString::from(
            "token".to_owned(),
        )))
    };
    let first = green_fixture().unwrap();
    let mut second = green_fixture().unwrap();
    second.number = 9;
    second.url = "https://github.com/example/project/pull/9".into();
    let mut merge = RailMerge::default();
    let action = Action::Merge(MergeMethod::Squash);
    let allowed = [MergeMethod::Squash];
    merge
        .begin(
            Target::try_from(&first).unwrap(),
            &first.url,
            action.clone(),
            &allowed,
            token(),
        )
        .unwrap();
    assert!(merge.actions.running().is_some());
    assert!(
        merge
            .begin(
                Target::try_from(&second).unwrap(),
                &second.url,
                action,
                &allowed,
                token(),
            )
            .is_err(),
        "busy"
    );
    assert_eq!(merge.url.as_deref(), Some(first.url.as_str()));
    assert_eq!(
        merge.actions.target().map(|target| target.number),
        Some(first.number),
        "the running merge keeps its pull request and label"
    );
}
