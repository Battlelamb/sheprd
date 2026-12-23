use super::*;

const URL: &str = "https://github.com/example/project/pull/8";

fn reviewer(login: &str, verdict: Verdict) -> Reviewer {
    Reviewer {
        id: Some(format!("U_{login}")),
        login: login.into(),
        name: login.into(),
        avatar: None,
        bot: false,
        unresolved: 0,
        verdict,
    }
}

#[test]
fn a_failed_read_keeps_the_names_and_waits_longer() {
    let start = Instant::now();
    let mut reviewers = RailReviewers::default();
    assert!(reviewers.due(URL, start));
    let maya = vec![reviewer("maya", Verdict::Approved)];
    reviewers.finish(URL, Some(maya.clone()), start);
    assert!(!reviewers.due(URL, start));
    assert!(reviewers.due(&URL.to_uppercase(), start + EVERY));
    reviewers.finish(URL, None, start + EVERY);
    assert_eq!(reviewers.get(URL), maya);
    assert!(!reviewers.due(URL, start + EVERY * 2));
    assert!(reviewers.due(URL, start + EVERY + RETRY));
}

#[test]
fn the_oldest_read_makes_room() {
    let start = Instant::now();
    let mut reviewers = RailReviewers::default();
    for index in 0..=MAX_KEPT {
        let at = start + Duration::from_secs(index as u64);
        reviewers.finish(
            &format!("{URL}{index}"),
            Some(vec![reviewer("maya", Verdict::Waiting)]),
            at,
        );
    }
    assert_eq!(reviewers.read.len(), MAX_KEPT);
    assert!(reviewers.get(&format!("{URL}0")).is_empty());
}

#[test]
fn only_a_known_person_can_be_asked() {
    let mut reviewers = RailReviewers::default();
    let mut app = reviewer("greptile-apps", Verdict::Commented);
    app.id = None;
    reviewers.finish(
        URL,
        Some(vec![app, reviewer("maya", Verdict::ChangesRequested)]),
        Instant::now(),
    );
    let target = || Target::try_from(&crate::pull_request::fixture().unwrap()).unwrap();
    let token = || ServerToken::github(Arc::new("fixture-token".into()));
    assert!(
        reviewers
            .ask(target(), URL, "greptile-apps", token())
            .is_err()
    );
    assert!(reviewers.ask(target(), URL, "nobody", token()).is_err());
    assert!(reviewers.ask(target(), URL, "maya", token()).is_ok());
    assert!(reviewers.asking(URL, "maya"));
    assert!(
        reviewers.ask(target(), URL, "maya", token()).is_err(),
        "one at a time"
    );
}

#[test]
fn a_read_from_before_the_request_does_not_undo_it() {
    let now = Instant::now();
    let mut reviewers = RailReviewers::default();
    let before = || Some(vec![reviewer("maya", Verdict::ChangesRequested)]);
    reviewers.finish(URL, before(), now);
    reviewers.in_flight.insert(key(URL));
    assert_eq!(reviewers.asked(URL, "maya".into()), "maya");
    reviewers.finish(URL, before(), now);
    assert_eq!(reviewers.get(URL)[0].verdict, Verdict::Waiting);
    assert!(reviewers.due(URL, now + EVERY), "it is read again");

    // One that began after it is the newer answer.
    reviewers.in_flight.insert(key(URL));
    reviewers.finish(URL, before(), now + EVERY);
    assert_eq!(reviewers.get(URL)[0].verdict, Verdict::ChangesRequested);
    // Dropped from the cache meanwhile, it is still named.
    assert_eq!(
        reviewers.asked("https://example.com", "maya".into()),
        "maya"
    );
}
