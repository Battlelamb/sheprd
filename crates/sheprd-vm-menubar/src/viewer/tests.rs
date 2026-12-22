use super::*;

#[test]
fn the_screen_says_why_it_shows_nothing_or_takes_no_input() {
    let now = Instant::now();
    let mut state = ViewerState::default();
    let line = |state: &ViewerState, controlling, now| status_line(state, controlling, now);
    assert_eq!(line(&state, false, now).as_deref(), Some("Connecting…"));

    state.status = ViewerStatus::Live;
    assert_eq!(line(&state, false, now), None);
    assert_eq!(line(&state, true, now), None);

    state.view_only_hint_at = Some(now);
    assert!(line(&state, false, now).is_some_and(|text| text.contains("Take over")));
    assert_eq!(line(&state, false, now + Duration::from_secs(10)), None);

    state.input_error = Some("Sheprd Agent refused: no access".into());
    assert_eq!(
        line(&state, true, now).as_deref(),
        Some("Sheprd Agent refused: no access")
    );

    state.status = ViewerStatus::Failed("VM is not running".into());
    assert_eq!(
        line(&state, true, now).as_deref(),
        Some("VM is not running")
    );
}

#[test]
fn published_leases_follow_the_worker() {
    let leases = HumanLeases::default();
    assert_eq!(leases.get("cast"), None);
    let mut held = HashMap::new();
    held.insert("cast".to_owned(), LeaseId::new("lease-1"));
    leases.publish(&held);
    assert_eq!(leases.get("cast"), Some(LeaseId::new("lease-1")));
    leases.publish(&HashMap::new());
    assert_eq!(leases.get("cast"), None);
}
