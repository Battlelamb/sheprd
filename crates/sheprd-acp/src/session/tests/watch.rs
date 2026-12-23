//! Pull requests the chat watches waking its agent.

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use super::*;
use crate::watch::{Check, CheckOutcome, Snapshot, Watches};
use sheprd_chat_protocol::{PullRequest, watch};

fn checks(outcome: &CheckOutcome) -> Snapshot {
    Snapshot {
        head: "abc".to_owned(),
        checks: vec![Check {
            id: "run:1".to_owned(),
            outcome: outcome.clone(),
            url: None,
        }],
        complete: true,
        ..Snapshot::default()
    }
}

/// A session whose looks at GitHub answer with `outcome` as it is then.
fn watching(outcome: &Arc<Mutex<CheckOutcome>>) -> Harness {
    let mut harness = ready();
    let outcome = Arc::clone(outcome);
    harness.session.watches = Watches::new(Arc::new(move |_: &PullRequest, _: &Path| {
        Ok(checks(&outcome.lock().unwrap()))
    }));
    harness
}

fn create_call(harness: &mut Harness) {
    harness.update(json!({
        "sessionUpdate": "tool_call", "toolCallId": "create",
        "title": "`gh pr create --fill`", "kind": "execute", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text",
            "text": "https://github.com/o/r/pull/9"}}],
    }));
}

/// Ticks at `at` until the looks it starts have answered.
fn tick(harness: &mut Harness, at: Instant) {
    for _ in 0..200 {
        harness.session.tick(at);
        std::thread::sleep(Duration::from_millis(5));
        harness.session.tick(at);
        let listed = watch::listed(&harness.transcript().rail_panels);
        if listed.iter().all(|row| row.status != "looking…") {
            return;
        }
    }
}

fn prompts(harness: &Harness) -> Vec<String> {
    harness
        .sent()
        .into_iter()
        .filter(|request| request["method"] == "session/prompt")
        .map(|request| request.to_string())
        .collect()
}

#[test]
fn a_pull_request_the_agent_opens_is_watched_and_its_failure_wakes_it() {
    let outcome = Arc::new(Mutex::new(CheckOutcome::Pending));
    let mut harness = watching(&outcome);
    create_call(&mut harness);
    let start = Instant::now();
    tick(&mut harness, start);
    let listed = watch::listed(&harness.transcript().rail_panels);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].url, "https://github.com/o/r/pull/9");
    assert_eq!(listed[0].status, "1 of 1 checks running");
    harness.sent();
    *outcome.lock().unwrap() = CheckOutcome::Failed("failed");
    let later = start + Duration::from_secs(21);
    tick(&mut harness, later);
    assert!(prompts(&harness).is_empty(), "gathered for a moment");
    harness.session.tick(later + Duration::from_secs(20));
    let sent = prompts(&harness);
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("The person did not write this"),
        "{}",
        sent[0]
    );
    assert!(sent[0].contains("A check failed."), "{}", sent[0]);
    assert!(
        sent[0].contains("It names no check or account"),
        "{}",
        sent[0]
    );
    let transcript = harness.transcript();
    assert_eq!(transcript.briefs.len(), 1, "marked as not the person's");
}

#[test]
fn the_agent_watches_and_stops_by_command() {
    let outcome = Arc::new(Mutex::new(CheckOutcome::Pending));
    let mut harness = watching(&outcome);
    let url = "https://github.com/o/r/pull/3".to_owned();
    harness.command(
        1,
        Command::WatchPullRequest {
            url: format!(" {url}/checks "),
            each: false,
        },
    );
    assert_eq!(harness.session.handled.back().unwrap().1, None);
    let listed = watch::listed(&harness.transcript().rail_panels);
    assert_eq!(listed[0].url, url, "listed at once");
    harness.command(
        1,
        Command::WatchPullRequest {
            url: "o/r#3".to_owned(),
            each: false,
        },
    );
    assert_eq!(
        harness.session.handled.back().unwrap().1,
        Some(Rejection::InvalidPullRequest)
    );
    harness.command(1, Command::UnwatchPullRequest { url: None });
    assert!(watch::listed(&harness.transcript().rail_panels).is_empty());
    assert!(
        harness
            .transcript()
            .rail_panels
            .iter()
            .all(|panel| panel.id != watch::PANEL_ID)
    );
    // A pull request the agent pushes to is watched until stopped, and a
    // stopped one is not watched again when it is pushed to.
    create_call(&mut harness);
    tick(&mut harness, Instant::now());
    let listed = watch::listed(&harness.transcript().rail_panels);
    assert_eq!(listed[0].url, "https://github.com/o/r/pull/9");
    harness.command(
        1,
        Command::UnwatchPullRequest {
            url: Some(listed[0].url.clone()),
        },
    );
    create_call(&mut harness);
    tick(&mut harness, Instant::now());
    assert!(watch::listed(&harness.transcript().rail_panels).is_empty());
}

#[test]
fn a_watch_the_rail_has_no_room_to_list_is_refused() {
    let outcome = Arc::new(Mutex::new(CheckOutcome::Pending));
    let mut harness = watching(&outcome);
    for index in 0..sheprd_chat_protocol::MAX_RAIL_PANELS {
        let panel = sheprd_chat_protocol::RailPanel {
            id: format!("p{index}"),
            title: "Panel".to_owned(),
            icon: None,
            badge: None,
            pinned: false,
            below_header: None,
            body: Vec::new(),
        };
        harness.command(
            1,
            Command::UpsertRailPanel {
                panel: Box::new(panel),
            },
        );
        assert_eq!(harness.session.handled.back().unwrap().1, None);
    }
    harness.command(
        1,
        Command::WatchPullRequest {
            url: "https://github.com/o/r/pull/3".to_owned(),
            each: false,
        },
    );
    assert_eq!(
        harness.session.handled.back().unwrap().1,
        Some(Rejection::TooManyRailPanels)
    );
    create_call(&mut harness);
    tick(&mut harness, Instant::now());
    assert!(harness.session.watches.listed().is_empty(), "not hidden");
}
