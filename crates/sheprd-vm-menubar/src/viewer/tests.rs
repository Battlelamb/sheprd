use super::*;

#[test]
fn the_screen_says_why_it_shows_nothing_or_takes_no_input() {
    let seconds = Duration::from_secs;
    assert_eq!(
        status_line(false, Some(seconds(1)), None),
        Some("Connecting…")
    );
    let says = |line: Option<&str>, part| line.is_some_and(|line| line.contains(part));
    let slow = Some(seconds(20));
    assert!(says(status_line(false, slow, None), "take over to wake"));
    assert!(says(status_line(true, slow, None), "Click here"));
    assert_eq!(status_line(false, None, None), None);
    let now = Some(seconds(1));
    assert!(says(status_line(false, None, now), "Take over"));
    assert!(says(status_line(false, slow, now), "Take over to use"));
    assert_eq!(status_line(true, None, now), None);
    assert_eq!(status_line(false, None, Some(seconds(10))), None);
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
