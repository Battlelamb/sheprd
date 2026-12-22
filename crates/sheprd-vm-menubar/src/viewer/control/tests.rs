use super::*;

#[test]
fn take_over_shows_progress_until_the_lease_arrives() {
    let mut switch = ControlSwitch::default();
    let t0 = Instant::now();
    assert_eq!(switch.button(false, t0), ControlButton::TakeOver);
    assert_eq!(switch.press(false, t0), Some(true));
    assert_eq!(switch.button(false, t0), ControlButton::TakingOver);
    // A second press while waiting does nothing.
    assert_eq!(switch.press(false, t0), None);
    let later = t0 + Duration::from_millis(400);
    assert_eq!(switch.button(true, later), ControlButton::Release);
    assert!(!switch.stalled(later));
}

#[test]
fn release_shows_progress_until_the_lease_is_gone() {
    let mut switch = ControlSwitch::default();
    let t0 = Instant::now();
    assert_eq!(switch.press(true, t0), Some(false));
    assert_eq!(switch.button(true, t0), ControlButton::Releasing);
    assert_eq!(switch.button(false, t0), ControlButton::TakeOver);
}

#[test]
fn a_request_that_never_lands_is_reported_then_forgotten() {
    let mut switch = ControlSwitch::default();
    let t0 = Instant::now();
    switch.press(false, t0);
    let timeout = t0 + SWITCH_TIMEOUT;
    assert_eq!(switch.button(false, timeout), ControlButton::TakeOver);
    assert!(switch.stalled(timeout));
    assert!(!switch.stalled(timeout + STALLED_NOTICE));
    // Pressing again clears the notice.
    assert_eq!(switch.press(false, timeout), Some(true));
    assert!(!switch.stalled(timeout));
}

#[test]
fn labels_and_enabled_states() {
    assert_eq!(ControlButton::TakeOver.label(), "Take Over");
    assert_eq!(ControlButton::Releasing.label(), "Releasing…");
    assert!(ControlButton::Release.enabled());
    assert!(!ControlButton::TakingOver.enabled());
}
