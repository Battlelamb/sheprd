use super::*;
use crate::pull_request::{PullRequest, Reported, Tone, View};

fn reported(number: u64, tone: Tone) -> PullRequest {
    PullRequest::reported(&Reported {
        number,
        url: &format!("https://github.com/acme/api/pull/{number}"),
        title: "Reported",
        state: State::Open,
        tone,
        branch: "feature",
        head_oid: "",
        details: None,
    })
}

#[test]
fn a_devices_reported_answers_show_without_asking_github() {
    let now = Instant::now();
    let mut peer = Peer::new();
    let view = View {
        origin: Origin::Ssh("studio".into()),
        login: "@host".into(),
    };
    let first = input("feature");
    let second = input("other");
    peer.cache.report(
        &view,
        vec![
            (first.clone(), Some(reported(7, Tone::Ready))),
            (second.clone(), None),
        ],
        now,
    );
    assert_eq!(
        peer.cache.peek_input(&view, &first).map(|pr| pr.tone()),
        Some(Tone::Ready)
    );
    assert!(peer.cache.peek_input(&view, &second).is_none());
    // A finished answer of none tells apart from no answer at all.
    assert!(peer.cache.found_none(&view, &second));
    assert!(!peer.cache.found_none(&view, &first));
    assert!(
        peer.cache
            .holds(&view, [first.clone(), second.clone()].iter())
    );

    // Shown in place of lookups: the menus read it, and nothing is asked.
    assert!(peer.cache.show_reported(view.clone()));
    assert!(!peer.cache.show_reported(view.clone()));
    assert_eq!(peer.cache.get(&first).map(|pr| pr.number), Some(7));
    peer.cache.schedule([first.clone(), second.clone()], now);
    peer.cache.poll(now + Duration::from_secs(2));
    assert!(
        peer.incoming.try_recv().is_err(),
        "no lookup for a reported view"
    );

    // The next report replaces the last, forgetting what it leaves out.
    peer.cache.report(
        &view,
        vec![(first.clone(), Some(reported(7, Tone::Merged)))],
        now,
    );
    assert_eq!(
        peer.cache.get(&first).map(|pr| pr.tone()),
        Some(Tone::Merged)
    );
    assert!(peer.cache.lookup(&second).is_none());
    assert!(!peer.cache.found_none(&view, &second));
    assert!(
        !peer
            .cache
            .holds(&view, [first.clone(), second.clone()].iter())
    );

    // Signed-in lookups take over again once scoped.
    assert!(peer.cache.scope(
        (0, 1, String::new()),
        tokens(),
        "fixture",
        Origin::Ssh("studio".into())
    ));
    assert!(peer.cache.get(&first).is_none());
}

/// A pull request only another device reports carries no checks, so the chat
/// rail must read it from GitHub itself rather than treat the report as a
/// live lookup; and a lookup's own read wins over a fresher report.
#[test]
fn a_report_is_not_a_live_lookup_and_yields_to_one() {
    let now = Instant::now();
    let mut peer = Peer::new();
    let url = "https://github.com/acme/api/pull/7";
    let view = View {
        origin: Origin::Ssh("studio".into()),
        login: "@host".into(),
    };
    peer.cache.report(
        &view,
        vec![(input("feature"), Some(reported(7, Tone::Waiting)))],
        now,
    );
    assert!(!peer.cache.has_live(url), "a report is not a lookup");
    assert_eq!(
        peer.cache.by_url(url).map(|pr| pr.title.clone()),
        Some("Reported".into()),
        "with nothing better, the report still answers"
    );

    let mut read = reported(7, Tone::Ready);
    read.title = "Read".into();
    peer.cache.seed(input("feature"), read, now);
    // Reported again after the read: fresher, but without checks.
    peer.cache.report(
        &view,
        vec![(input("feature"), Some(reported(7, Tone::Waiting)))],
        now + Duration::from_secs(5),
    );
    assert!(peer.cache.has_live(url));
    assert_eq!(
        peer.cache.by_url(url).map(|pr| pr.title.clone()),
        Some("Read".into())
    );

    // A fresher report that it merged is news the read cannot have yet.
    peer.cache.report(
        &view,
        vec![(input("feature"), Some(reported(7, Tone::Merged)))],
        now + Duration::from_secs(10),
    );
    assert_eq!(
        peer.cache.by_url(url).map(|pr| pr.state),
        Some(State::Merged)
    );
}

/// A lookup no window refreshes any more, such as the signed-in view a
/// window left for its device's reports, must not freeze a pull request:
/// once its next read is overdue it is not live, and reports answer again.
#[test]
fn a_lookup_that_stopped_refreshing_yields_to_reports() {
    let now = Instant::now();
    let mut peer = Peer::new();
    let url = "https://github.com/acme/api/pull/7";
    let view = View {
        origin: Origin::Ssh("studio".into()),
        login: "@host".into(),
    };
    let mut read = reported(7, Tone::Ready);
    read.title = "Read".into();
    peer.cache.seed(input("feature"), read, now);
    assert!(peer.cache.show_reported(view.clone()));

    let later = now + Duration::from_secs(60);
    peer.cache.report(
        &view,
        vec![(input("feature"), Some(reported(7, Tone::Waiting)))],
        later,
    );
    let store = peer.cache.store.borrow();
    // Still on schedule: the read wins and the rail need not ask GitHub.
    assert!(store.live_by_url_at(url, later));
    assert_eq!(
        store.by_url_at(url, later).map(|pr| pr.title.clone()),
        Some("Read".into())
    );

    // Long overdue, even for an idle window: the report answers, and the
    // rail reads GitHub itself.
    let stale = now + Duration::from_secs(30 * 60);
    assert!(!store.live_by_url_at(url, stale));
    assert_eq!(
        store.by_url_at(url, stale).map(|pr| pr.title.clone()),
        Some("Reported".into())
    );
}
