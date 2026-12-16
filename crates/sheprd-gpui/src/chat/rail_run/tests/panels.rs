//! The panel runs share, row by row.
use crate::chat::rail_run::{
    panel::{Check, State, name, with_check},
    progress::Progress,
};
use sheprd_chat_protocol::{RailComponent, RailListItem, RailPanel, RailTone};
use std::time::Duration;

fn check(name: &str, state: State, output: &str) -> Check {
    let mut progress = Progress::default();
    output.lines().for_each(|line| progress.read(line));
    Check {
        name: name.into(),
        state,
        progress,
        elapsed: Duration::from_secs(75),
    }
}

fn add(panel: Option<&RailPanel>, check: &Check) -> RailPanel {
    let panel = with_check(panel, "tests", "Tests", check);
    panel.validate().unwrap();
    panel
}

fn list<'a>(panel: &'a RailPanel, list: &str) -> &'a [RailListItem] {
    panel
        .body
        .iter()
        .find_map(|component| match component {
            RailComponent::List { id, items } if id.as_deref() == Some(list) => {
                Some(items.as_slice())
            }
            _ => None,
        })
        .unwrap_or_default()
}

fn badge(panel: &RailPanel) -> (&str, RailTone) {
    let badge = panel.badge.as_ref().unwrap();
    (&badge.text, badge.tone)
}

#[test]
fn a_check_goes_from_running_to_green_in_its_own_row() {
    let started = add(None, &check("client", State::Running, ""));
    assert!(started.below_header.as_ref().unwrap().indeterminate);
    let half = "running 4 tests\ntest a ... ok\ntest b ... ok\n";
    let running = add(Some(&started), &check("client", State::Running, half));
    let row = &list(&running, "checks")[0];
    assert_eq!(row.value.as_deref(), Some("2/4"));
    assert_eq!(row.spark, Some(50));
    assert_eq!(row.subtitle.as_deref(), Some("2 passed · b"));
    assert_eq!(badge(&running), ("0/1", RailTone::Accent));

    let done = add(Some(&running), &check("client", State::Passed, half));
    assert_eq!(list(&done, "checks").len(), 1);
    let row = &list(&done, "checks")[0];
    assert_eq!(row.dot, RailTone::Success);
    assert_eq!(row.value.as_deref(), Some("1m 15s"));
    assert_eq!(row.spark, None);
    assert_eq!(badge(&done), ("passed", RailTone::Success));
    let bar = done.below_header.unwrap();
    assert_eq!((bar.value, bar.max), (Some(100), 100));
}

#[test]
fn failed_tests_are_listed_until_their_check_runs_again() {
    let one = add(None, &check("a", State::Failed, "test a::x ... FAILED"));
    let two = add(
        Some(&one),
        &check("b", State::Failed, "test b::y ... FAILED"),
    );
    let failed: Vec<_> = list(&two, "failures")
        .iter()
        .map(|row| (row.title.as_str(), row.subtitle.as_deref().unwrap()))
        .collect();
    assert_eq!(failed, [("b::y", "b"), ("a::x", "a")]);
    assert_eq!(badge(&two), ("2 failed", RailTone::Danger));

    let again = add(Some(&two), &check("a", State::Running, ""));
    assert_eq!(list(&again, "failures").len(), 1);
    let fixed = add(Some(&again), &check("a", State::Passed, ""));
    let fixed = add(Some(&fixed), &check("b", State::Passed, ""));
    assert!(list(&fixed, "failures").is_empty());
    assert_eq!(badge(&fixed), ("passed", RailTone::Success));
}

#[test]
fn a_panel_stays_within_its_limits_whatever_tests_are_called() {
    let awful: String = (0..40)
        .map(|n| format!("test {n}{} ... FAILED\n", "\\\"é".repeat(200)))
        .collect();
    let mut panel = None;
    for n in 0..40 {
        let check = check(
            &name(&format!("{n} {}", "\"\\".repeat(300))),
            State::Failed,
            &awful,
        );
        panel = Some(add(panel.as_ref(), &check));
    }
    let panel = panel.unwrap();
    assert!(
        list(&panel, "checks")
            .last()
            .unwrap()
            .title
            .starts_with("39 ")
    );
    // A running check is never the one that makes room.
    let mut panel = add(None, &check("slow", State::Running, ""));
    for n in 0..30 {
        panel = add(Some(&panel), &check(&format!("c{n}"), State::Passed, ""));
    }
    assert_eq!(list(&panel, "checks")[0].title, "slow");
}

#[test]
fn names_lose_their_controls() {
    assert_eq!(name("cargo\ttest\n-p \u{1b}[31mx"), "cargo test -p [31mx");
    assert_eq!(name(" \n"), "check");
}

#[test]
fn live_recommendations_track_failed_checks_only() {
    use sheprd_remote_control::control::recommendations::failed_tests;
    let mut transcript = sheprd_chat_protocol::Transcript::new("Claude");
    for state in [State::Running, State::Failed, State::Stopped, State::Passed] {
        let panel = add(transcript.rail_panels.first(), &check("client", state, ""));
        transcript.rail_panels = vec![panel];
        assert_eq!(failed_tests(&transcript).is_some(), state == State::Failed);
    }
}
