#![allow(clippy::unwrap_used)]
use super::*;
use std::{cell::Cell, sync::Mutex};

const AFTER: Duration = Duration::from_secs(600);

#[test]
fn dims_only_after_the_idle_time() {
    let early = AFTER - Duration::from_secs(60);
    assert_eq!(next(false, early, Some(AFTER), || false), (false, LIT_POLL));
    let almost = AFTER - Duration::from_secs(1);
    assert_eq!(
        next(false, almost, Some(AFTER), || false),
        (false, Duration::from_secs(1))
    );
    assert_eq!(
        next(false, AFTER, Some(AFTER), || false),
        (true, DIMMED_POLL)
    );
}

#[test]
fn input_or_turning_the_setting_off_lights_the_display() {
    assert!(!next(true, Duration::ZERO, Some(AFTER), || false).0);
    assert!(!next(true, AFTER, None, || false).0);
    assert!(next(true, AFTER, Some(AFTER), || false).0);
}

#[test]
fn another_app_holding_the_display_prevents_dimming() {
    assert_eq!(next(false, AFTER, Some(AFTER), || true), (false, LIT_POLL));
    // One that starts later does not light an unattended display.
    assert!(next(true, AFTER, Some(AFTER), || true).0);
}

#[test]
fn ending_the_hold_lights_a_dimmed_display() {
    let (stop, stopped) = std::sync::mpsc::channel();
    let stop = Cell::new(Some(stop));
    let calls = Mutex::new(Vec::new());
    run(
        &stopped,
        || Some(AFTER),
        || AFTER,
        || false,
        |dim| {
            calls.lock().unwrap().push(dim);
            stop.take();
        },
    );
    assert_eq!(*calls.lock().unwrap(), [true, false]);
}

#[test]
fn a_lit_display_is_never_touched() {
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    drop(stop);
    run(
        &stopped,
        || Some(AFTER),
        || Duration::ZERO,
        || false,
        |_| panic!("changed a lit display"),
    );
}

/// Reads the real system, changing nothing: the queries must not crash.
#[test]
fn the_system_answers_idle_time_and_assertions() {
    let _ = idle();
    let _ = watched();
}

#[test]
fn dimming_keeps_a_tinted_curve_in_proportion() {
    // A warm tint, as a color temperature tool sets.
    let warm = Curve {
        red: vec![0., 0.5, 1.],
        green: vec![0., 0.4, 0.8],
        blue: vec![0., 0.25, 0.5],
    };
    let dim = warm.dimmed();
    assert_eq!(dim.red, [0., 0.5 * DIMMED, DIMMED]);
    assert_eq!(dim.blue, [0., 0.25 * DIMMED, 0.5 * DIMMED]);
    // What another Sheprd dimmed is never taken for the curve to restore.
    assert!(dim.is_dark());
    assert!(!warm.is_dark());
}
