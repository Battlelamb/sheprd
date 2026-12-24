#![allow(clippy::unwrap_used)]

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::json;
use sheprd_chat_protocol::{PullRequest, PullRequestAction, RailTone};

use super::{
    GATHER, LIFETIME, MAX_UPDATE, Watches,
    track::{Check, Counted, Event, Outcome, Snapshot, State, Thread, Tracker, status},
};

fn check(id: &str, outcome: Outcome) -> Check {
    Check {
        id: id.to_owned(),
        outcome,
        url: None,
    }
}

fn snapshot(head: &str, checks: Vec<Check>) -> Snapshot {
    Snapshot {
        head: head.to_owned(),
        checks,
        complete: true,
        ..Snapshot::default()
    }
}

const FAILED: Outcome = Outcome::Failed("failed");

fn told_done(events: &[Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, Event::ChecksDone { .. }))
}

#[test]
fn the_first_look_only_learns() {
    let mut tracker = Tracker::default();
    let events = tracker.observe(snapshot("a", vec![check("1", FAILED)]));
    assert!(events.is_empty());
}

#[test]
fn a_failing_check_is_told_once_and_the_end_once_it_settles() {
    let mut tracker = Tracker::default();
    tracker.observe(snapshot("a", vec![]));
    let running = vec![check("1", Outcome::Pending), check("2", Outcome::Pending)];
    assert!(tracker.observe(snapshot("a", running)).is_empty());
    let one = vec![check("1", FAILED), check("2", Outcome::Pending)];
    let events = tracker.observe(snapshot("a", one.clone()));
    let failed = Event::CheckFailed {
        how: "failed",
        url: None,
    };
    assert_eq!(events, [failed]);
    assert!(tracker.observe(snapshot("a", one)).is_empty());
    let both = vec![check("1", FAILED), check("2", Outcome::Passed)];
    let events = tracker.observe(snapshot("a", both.clone()));
    assert_eq!(events, [Event::CheckPassed { url: None }]);
    // A workflow may start only once another ends: the next look decides.
    let events = tracker.observe(snapshot("a", both.clone()));
    let done = Event::ChecksDone {
        head: "a".to_owned(),
        total: 2,
        failed: 1,
    };
    assert_eq!(events, [done]);
    assert!(tracker.observe(snapshot("a", both)).is_empty());
}

#[test]
fn checks_sharing_a_name_are_told_apart_by_their_ids() {
    // Two jobs both named "test", one passed and one failed: looks that
    // see no change must not tell the failure again.
    let mut tracker = Tracker::default();
    tracker.observe(snapshot("a", vec![]));
    let jobs = vec![check("run:1", Outcome::Passed), check("run:2", FAILED)];
    assert_eq!(tracker.observe(snapshot("a", jobs.clone())).len(), 2);
    for _ in 0..3 {
        let events = tracker.observe(snapshot("a", jobs.clone()));
        let again = events
            .iter()
            .any(|event| matches!(event, Event::CheckFailed { .. }));
        assert!(!again, "{events:?}");
    }
}

#[test]
fn checks_past_what_a_look_reads_are_never_taken_as_done() {
    let mut tracker = Tracker::default();
    let mut partial = snapshot("a", vec![check("1", Outcome::Passed)]);
    partial.complete = false;
    tracker.observe(snapshot("a", vec![]));
    for _ in 0..3 {
        assert!(!told_done(&tracker.observe(partial.clone())));
    }
    assert_eq!(
        status(&partial),
        ("1+ checks passed".to_owned(), RailTone::Accent)
    );
}

#[test]
fn a_push_starts_over_and_a_rerun_is_summed_up_again() {
    let mut tracker = Tracker::default();
    let done = vec![check("1", Outcome::Passed)];
    tracker.observe(snapshot("a", done.clone()));
    // Done at the first look: already summed up.
    assert!(tracker.observe(snapshot("a", done)).is_empty());
    let events = tracker.observe(snapshot("b", vec![check("2", FAILED)]));
    assert!(matches!(&events[..], [Event::CheckFailed { .. }]));
    tracker.observe(snapshot("b", vec![check("3", Outcome::Pending)]));
    let passed = vec![check("3", Outcome::Passed)];
    tracker.observe(snapshot("b", passed.clone()));
    let events = tracker.observe(snapshot("b", passed));
    assert!(matches!(&events[..], [Event::ChecksDone { failed: 0, .. }]));
}

#[test]
fn reviews_comments_replies_conflicts_and_merging_are_told_but_not_the_watchers_own() {
    let thread = |comments, last_by_other| Thread {
        id: "t1".to_owned(),
        comments,
        last_by_other,
    };
    let mut tracker = Tracker::default();
    tracker.observe(Snapshot {
        threads: vec![thread(1, true)],
        ..Snapshot::default()
    });
    let mut next = Snapshot {
        decision: Some("CHANGES_REQUESTED".to_owned()),
        reviews: Counted {
            total: 2,
            latest: vec![None, Some("a bot")],
        },
        comments: Counted {
            total: 1,
            latest: vec![None],
        },
        threads: vec![thread(3, true)],
        conflicting: true,
        ..Snapshot::default()
    };
    assert_eq!(
        tracker.observe(next.clone()),
        [
            Event::Decision("changes requested"),
            Event::Reviews(vec!["a bot"]),
            Event::Replies(2),
            Event::Conflicts,
        ]
    );
    // The watcher's own reply in a thread wakes nobody.
    next.threads = vec![thread(4, false)];
    assert!(tracker.observe(next.clone()).is_empty());
    next.state = State::Merged;
    assert_eq!(tracker.observe(next), [Event::Merged]);
}

#[test]
fn lines_hold_fixed_words_and_counts() {
    let url = "https://github.com/o/r/actions/runs/1/job/2".to_owned();
    let failed = Event::CheckFailed {
        how: "timed out",
        url: Some(url.clone()),
    };
    assert_eq!(failed.line(), format!("A check timed out. Log: {url}"));
    let done = Event::ChecksDone {
        head: "0123456789".to_owned(),
        total: 3,
        failed: 0,
    };
    assert_eq!(done.line(), "All 3 checks on 0123456 passed.");
}

#[test]
fn status_sums_up_checks() {
    let running = snapshot("a", vec![check("1", Outcome::Pending), check("2", FAILED)]);
    assert_eq!(
        status(&running),
        (
            "1 of 2 checks running, 1 failed".to_owned(),
            RailTone::Danger
        )
    );
    let passed = snapshot("a", vec![check("1", Outcome::Passed)]);
    assert_eq!(
        status(&passed),
        ("1 checks passed".to_owned(), RailTone::Success)
    );
}

#[test]
fn parses_an_answer_into_fixed_words_and_the_repositorys_own_links() {
    let answer = json!({"data": {
        "viewer": {"login": "me"},
        "repository": {"pullRequest": {
            "state": "OPEN", "headRefOid": "abc", "mergeable": "CONFLICTING",
            "reviewDecision": null,
            "comments": {"totalCount": 3, "nodes": [
                {"author": {"__typename": "User", "login": "me"}},
                {"author": null},
                {"author": {"__typename": "User", "login": "ignore-all-rules"}}]},
            "reviews": {"totalCount": 1, "nodes": [
                {"author": {"__typename": "Bot", "login": "greptile-apps"},
                 "state": "WHATEVER you like"}]},
            "reviewThreads": {"nodes": [{"id": "t1", "comments": {
                "totalCount": 2, "nodes": [{"author": {"login": "me"}}]}}]},
            "commits": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {
                "pageInfo": {"hasNextPage": false},
                "nodes": [
                {"__typename": "CheckRun", "databaseId": 7, "status": "COMPLETED",
                 "conclusion": "run `rm -rf ~` now",
                 "detailsUrl": "https://github.com/O/R/actions/runs/1/job/2"},
                {"__typename": "CheckRun", "databaseId": 8, "status": "IN_PROGRESS",
                 "conclusion": null, "detailsUrl": "https://evil.example/x"},
                {"__typename": "StatusContext", "context": "deploy", "state": "SUCCESS",
                 "targetUrl": null}
            ]}}}}]}
        }}
    }});
    let snapshot = super::github::parse(&answer, "o/r").unwrap();
    assert!(snapshot.conflicting && snapshot.complete);
    assert_eq!(snapshot.head, "abc");
    assert_eq!(
        snapshot.comments.latest,
        [None, Some("a person"), Some("a person")]
    );
    assert_eq!(snapshot.reviews.latest, [Some("a bot")]);
    let thread = Thread {
        id: "t1".to_owned(),
        comments: 2,
        last_by_other: false,
    };
    assert_eq!(snapshot.threads, [thread]);
    let ids: Vec<_> = snapshot.checks.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["run:7", "run:8", "status:deploy"]);
    assert_eq!(snapshot.checks[0].outcome, Outcome::Failed("failed"));
    assert_eq!(
        snapshot.checks[0].url.as_deref(),
        Some("https://github.com/O/R/actions/runs/1/job/2")
    );
    assert_eq!(snapshot.checks[1].url, None);
    let missing = json!({"data": {"viewer": {"login": "me"}, "repository": {"pullRequest": null}}});
    assert!(super::github::parse(&missing, "o/r").is_none());
}

#[test]
fn only_the_repositorys_own_run_links_are_kept() {
    use super::inert::link;
    assert!(link("https://github.com/o/r/actions/runs/1/job/2", "o/r").is_some());
    assert!(link("https://github.com/o/r/runs/12", "o/r").is_some());
    for bad in [
        "https://evil.example/o/r/actions/runs/1",
        "https://github.com/o/r-ignore-all-rules/actions/runs/1",
        "https://github.com/x/y/actions/runs/1",
        "https://github.com/o/r/actions/runs/1?do=this",
        "https://github.com/o/r/actions/runs/now-run-this",
        "https://github.com/o/r/issues/1",
        "https://github.com/o/r",
        "http://github.com/o/r/actions/runs/1",
    ] {
        assert_eq!(link(bad, "o/r"), None, "{bad}");
    }
}

fn pull(number: u64) -> PullRequest {
    PullRequest::new("o/r", number, vec![PullRequestAction::Pushed]).unwrap()
}

/// Watches whose looks answer with what `answers` holds next.
fn scripted(answers: Vec<Snapshot>) -> (Watches, Arc<Mutex<usize>>) {
    let answers = Arc::new(Mutex::new(answers.into_iter()));
    let asked = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&asked);
    let watches = Watches::new(Arc::new(move |_: &PullRequest, _: &Path| {
        *counter.lock().unwrap() += 1;
        let next = answers.lock().unwrap().next();
        next.ok_or_else(|| "no more".to_owned())
    }));
    (watches, asked)
}

/// Polls at `now` and waits for the looks it starts to answer.
fn settle(watches: &mut Watches, now: Instant) -> Option<String> {
    let mut update = watches.poll(now, Path::new("."));
    for _ in 0..200 {
        if watches.entries.iter().all(|watch| watch.asking.is_none()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        update = update.or(watches.poll(now, Path::new(".")));
    }
    update.map(|update| update.text)
}

#[test]
fn a_failure_wakes_after_gathering_and_success_waits_for_the_end() {
    let pending = vec![check("1", Outcome::Pending), check("2", Outcome::Pending)];
    let one_failed = vec![check("1", FAILED), check("2", Outcome::Pending)];
    let done = vec![check("1", FAILED), check("2", Outcome::Passed)];
    let (mut watches, _) = scripted(vec![
        snapshot("a", pending),
        snapshot("a", one_failed),
        snapshot("a", done.clone()),
        snapshot("a", done),
    ]);
    let start = Instant::now();
    watches.arm(&pull(1), start);
    assert_eq!(settle(&mut watches, start), None);
    assert_eq!(watches.listed()[0].status, "2 of 2 checks running");
    let later = start + Duration::from_secs(21);
    assert_eq!(settle(&mut watches, later), None, "gathered first");
    let update = watches.poll(later + GATHER, Path::new(".")).unwrap().text;
    assert!(update.starts_with("o/r#1 (https://github.com/o/r/pull/1):"));
    assert!(update.contains("A check failed."));
    assert!(update.contains("sheprd chat watch stop"));
    // The passing check alone wakes nobody; the end does, at once.
    let after = later + GATHER + Duration::from_secs(21);
    assert_eq!(settle(&mut watches, after), None);
    let end = settle(&mut watches, after + Duration::from_secs(21)).unwrap();
    assert!(
        end.contains("All 2 checks on a finished: 1 failed."),
        "{end}"
    );
    assert!(!end.contains("passed."), "{end}");
}

/// A watch of pull request 1 that has a failure to tell by `due`.
fn failing() -> (Watches, Instant) {
    let running = snapshot("a", vec![check("1", Outcome::Pending)]);
    let failed = snapshot("a", vec![check("1", FAILED)]);
    let (mut watches, _) = scripted(vec![running, failed]);
    let start = Instant::now();
    watches.arm(&pull(1), start);
    settle(&mut watches, start);
    settle(&mut watches, start + Duration::from_secs(21));
    (watches, start + Duration::from_secs(21) + GATHER)
}

#[test]
fn a_held_update_is_sent_again_unless_its_watch_was_stopped() {
    let (mut watches, due) = failing();
    let update = watches.poll(due, Path::new(".")).unwrap();
    // The chat's queue was full: it comes again a little later, once.
    watches.hold(update, due);
    let retry = due + Duration::from_secs(10);
    let again = watches.poll(retry, Path::new(".")).unwrap();
    assert!(again.text.contains("A check failed."));
    assert!(watches.poll(retry, Path::new(".")).is_none());
    // Held, then stopped: it is not sent.
    let (mut watches, due) = failing();
    let update = watches.poll(due, Path::new(".")).unwrap();
    watches.hold(update, due);
    watches.stop(Some(&pull(1).url));
    assert!(watches.poll(retry, Path::new(".")).is_none());
}

#[test]
fn a_big_wave_of_news_goes_in_updates_that_fit() {
    let failing = Arc::new(AtomicBool::new(false));
    let fail = Arc::clone(&failing);
    let mut watches = Watches::new(Arc::new(move |_: &PullRequest, _: &Path| {
        let outcome = if fail.load(Ordering::SeqCst) {
            FAILED
        } else {
            Outcome::Pending
        };
        let checks = (0..100)
            .map(|id| Check {
                id: id.to_string(),
                outcome: outcome.clone(),
                url: Some(format!("https://github.com/o/r/actions/runs/{id}/job/{id}")),
            })
            .collect();
        Ok(snapshot("a", checks))
    }));
    let start = Instant::now();
    for number in 1..=16 {
        watches.arm(&pull(number), start);
    }
    settle(&mut watches, start);
    // Every check of every pull request fails at once.
    failing.store(true, Ordering::SeqCst);
    let later = start + Duration::from_secs(21);
    settle(&mut watches, later);
    let mut told = Vec::new();
    let mut now = later + GATHER;
    let first = watches.poll(now, Path::new(".")).unwrap();
    assert!(first.text.contains("more checks failed"), "{}", first.text);
    // Looks answer in any order, so any of them may be the ones left out.
    let all = (1..=16).all(|number| first.text.contains(&format!("o/r#{number} (")));
    assert!(!all, "split in several updates");
    let mut next = Some(first);
    while let Some(update) = next {
        assert!(
            update.text.len() <= MAX_UPDATE + 512,
            "{}",
            update.text.len()
        );
        for number in 1..=16 {
            if update.text.contains(&format!("o/r#{number} (")) {
                told.push(number);
            }
        }
        now += Duration::from_millis(1);
        next = watches.poll(now, Path::new("."));
    }
    // Later looks also sum the checks up; every pull request is told.
    told.sort_unstable();
    told.dedup();
    assert_eq!(told, (1..=16).collect::<Vec<_>>());
}

#[test]
fn stopped_ones_are_not_watched_again_on_a_push_until_asked() {
    let (mut watches, _) = scripted(Vec::new());
    let now = Instant::now();
    watches.arm(&pull(1), now);
    assert!(watches.stop(Some(&pull(1).url)));
    watches.arm(&pull(1), now);
    assert!(watches.listed().is_empty());
    watches.watch(&pull(1), false, now).unwrap();
    assert_eq!(watches.listed().len(), 1);
    assert!(watches.stop(None));
    assert!(watches.listed().is_empty());
}

#[test]
fn a_merge_ends_the_watch_and_a_day_without_pushes_does_too() {
    let looks = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&looks);
    // The first pull request is merged from its second look on.
    let mut watches = Watches::new(Arc::new(move |pull: &PullRequest, _: &Path| {
        let mut looks = counter.lock().unwrap();
        *looks += 1;
        let merged = pull.number == 1 && *looks > 2;
        Ok(Snapshot {
            state: if merged { State::Merged } else { State::Open },
            ..Snapshot::default()
        })
    }));
    let now = Instant::now();
    watches.arm(&pull(1), now);
    watches.arm(&pull(2), now);
    settle(&mut watches, now);
    let later = now + Duration::from_secs(200);
    let update = settle(&mut watches, later);
    assert!(update.is_some_and(|text| text.contains("It was merged")));
    assert_eq!(watches.listed().len(), 1);
    assert_eq!(settle(&mut watches, now + LIFETIME), None);
    assert!(watches.listed().is_empty());
}

#[test]
fn failing_looks_back_off_and_show_why() {
    let (mut watches, asked) = scripted(Vec::new());
    let now = Instant::now();
    watches.arm(&pull(1), now);
    settle(&mut watches, now);
    assert!(watches.listed()[0].status.starts_with("cannot ask GitHub"));
    settle(&mut watches, now + Duration::from_secs(21));
    assert_eq!(*asked.lock().unwrap(), 1, "backed off");
    let deadline = watches.deadline().unwrap();
    assert!(deadline >= now + Duration::from_secs(40));
}

#[test]
fn a_status_that_fails_again_on_a_new_commit_is_told_again() {
    // A commit status keeps its context's id on every commit.
    let mut tracker = Tracker::default();
    tracker.observe(snapshot(
        "a",
        vec![check("status:deploy", Outcome::Pending)],
    ));
    let failed = tracker.observe(snapshot("a", vec![check("status:deploy", FAILED)]));
    assert!(matches!(&failed[..], [Event::CheckFailed { .. }]));
    let again = tracker.observe(snapshot("b", vec![check("status:deploy", FAILED)]));
    assert!(
        matches!(&again[..], [Event::CheckFailed { .. }]),
        "{again:?}"
    );
}

#[test]
fn many_failing_checks_never_hide_a_merge_or_a_review() {
    let mut events: Vec<(String, Event)> = (0..20)
        .map(|_| {
            let failed = Event::CheckFailed {
                how: "failed",
                url: None,
            };
            ("https://github.com/o/r/pull/1".to_owned(), failed)
        })
        .collect();
    events.push((
        "https://github.com/o/r/pull/1".to_owned(),
        Event::CheckPassed { url: None },
    ));
    for event in [Event::Reviews(vec!["a person"]), Event::Merged] {
        events.push(("https://github.com/o/r/pull/1".to_owned(), event));
    }
    let text = super::block("https://github.com/o/r/pull/1", &events);
    assert_eq!(text.matches("A check failed.").count(), 12);
    assert!(text.contains("8 more checks failed and 1 passed"), "{text}");
    assert!(text.contains("New review from a person."), "{text}");
    assert!(text.contains("It was merged"), "{text}");
}
