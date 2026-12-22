use super::*;

#[test]
fn title_says_whether_input_reaches_the_guest() {
    let now = Instant::now();
    let mut state = ViewerState::default();
    assert_eq!(
        window_title("cast", &state, false, false, now),
        "cast — Connecting…"
    );

    state.status = ViewerStatus::Live;
    assert_eq!(
        window_title("cast", &state, false, false, now),
        "cast — View only"
    );
    assert_eq!(
        window_title("cast", &state, true, false, now),
        "cast — Controlling"
    );

    state.view_only_hint_at = Some(now);
    assert!(window_title("cast", &state, false, false, now).contains("click Take Over"));
    let later = now + Duration::from_secs(10);
    assert_eq!(
        window_title("cast", &state, false, false, later),
        "cast — View only"
    );

    state.input_error = Some("Sheprd Agent refused: no access".into());
    assert_eq!(
        window_title("cast", &state, true, false, now),
        "cast — Controlling · Sheprd Agent refused: no access"
    );

    state.status = ViewerStatus::Failed("VM is not running".into());
    assert_eq!(
        window_title("cast", &state, true, false, now),
        "cast — VM is not running"
    );
}

#[test]
fn title_says_when_control_did_not_change() {
    let state = ViewerState {
        status: ViewerStatus::Live,
        ..ViewerState::default()
    };
    assert_eq!(
        window_title("cast", &state, false, true, Instant::now()),
        "cast — View only · control did not change, see the menu bar"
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
