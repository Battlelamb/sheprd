use super::*;

#[test]
fn arrow_lifts_and_returns_with_the_fill() {
    let now = motion::now();
    let mut hover = Hover::default();
    assert_eq!(hover.frame(now, false), (0., 0., false));
    hover.set(true, now, false);
    let end = now + Duration::from_millis(100);
    assert_eq!(hover.frame(end, false), (1., -2., false));
    hover.set(false, end, false);
    assert_eq!(hover.frame(end + HOVER, false), (0., 0., false));
}

#[test]
fn leaving_mid_lift_reverses_without_a_jump() {
    let now = motion::now();
    let mut hover = Hover::default();
    hover.set(true, now, false);
    let turn = now + HOVER / 2;
    let frame = hover.frame(turn, false);
    assert!(frame.0 > 0. && frame.0 < 1. && frame.2);
    assert_eq!(frame.1, -2. * frame.0);
    hover.set(false, turn, false);
    assert_eq!(hover.frame(turn, false), frame);
    assert!(hover.frame(turn + HOVER / 2, false).0 < frame.0);
}

#[test]
fn reduced_motion_changes_only_the_fill_immediately() {
    let now = motion::now();
    let mut hover = Hover::default();
    hover.set(true, now, true);
    assert_eq!(hover.frame(now, true), (1., 0., false));
    hover.set(false, now, true);
    assert_eq!(hover.frame(now, true), (0., 0., false));
}
