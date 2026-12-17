//! Animation behavior for expanding and folding the long-form Markdown editor:
//! smooth enter/leave easing, mid-way reversal, height interpolation from the
//! measured collapsed composer to the expanded share, and Reduce Motion.

use crate::chat::long_form::{LongForm, TRANSCRIPT_SHARE, chrome_opacity, lerp_height};
use crate::motion;
use std::time::Instant;

#[test]
fn opening_and_closing_ease_and_reverse_from_midway() {
    let start = Instant::now();
    let mut editor = LongForm::default();
    editor.body_height().set(800.);
    editor.transcript_height().set(660.);
    editor.collapsed_height().set(100.);

    // Initially settled closed.
    assert_eq!(editor.shown_raw(start), 0.);
    assert!(!editor.moving_raw(start));
    assert_eq!(editor.animated_height(0.), None);

    // Opening projects the exact expanded height and starts at 0.
    editor.set_open(true, start, false);
    assert!(editor.open);
    assert!(editor.moving_raw(start));
    assert_eq!(editor.shown_raw(start), 0.);

    let mid = start + motion::ENTER / 2;
    let shown_mid = editor.shown_raw(mid);
    assert!(shown_mid > 0.5 && shown_mid < 1., "mid open: {shown_mid}");
    let projected_expanded = 100. + 660. - 800. * TRANSCRIPT_SHARE;
    let height_mid = editor.animated_height(shown_mid).expect("height mid-open");
    assert!(
        (height_mid - lerp_height(100., projected_expanded, shown_mid)).abs() < 0.01,
        "{height_mid} vs {}",
        lerp_height(100., projected_expanded, shown_mid)
    );

    // Settled open.
    let done = start + motion::ENTER;
    assert_eq!(editor.shown_raw(done), 1.);
    assert!(!editor.moving_raw(done));
    assert_eq!(editor.animated_height(1.), None);

    // Closing starts from 1 and settles at 0 after LEAVE.
    editor.set_open(false, done, false);
    assert!(!editor.open);
    assert!(editor.moving_raw(done));
    let close_mid = done + motion::LEAVE / 2;
    let shown_close = editor.shown_raw(close_mid);
    assert!(
        shown_close > 0. && shown_close < 0.5,
        "mid close: {shown_close}"
    );
    assert!(editor.animated_height(shown_close).is_some());

    // Reversing mid-close resumes smoothly from where it is rather than jumping.
    editor.set_open(true, close_mid, false);
    let resumed = editor.shown_raw(close_mid);
    assert!(
        (resumed - shown_close).abs() < 0.02,
        "reversed from {shown_close} -> {resumed}"
    );
    assert!(editor.moving_raw(close_mid));

    let closed_end = done + motion::LEAVE * 2;
    editor.set_open(false, closed_end, false);
    assert_eq!(editor.shown_raw(closed_end + motion::LEAVE), 0.);
    assert!(!editor.moving_raw(closed_end + motion::LEAVE));
}

#[test]
fn instant_open_and_close_settle_immediately_for_reduced_motion() {
    let start = Instant::now();
    let mut editor = LongForm::default();
    editor.set_open(true, start, true);
    assert_eq!(editor.shown_raw(start), 1.);
    assert!(!editor.moving_raw(start));

    editor.set_open(false, start, true);
    assert_eq!(editor.shown_raw(start), 0.);
    assert!(!editor.moving_raw(start));
}

#[test]
fn chrome_opacity_and_height_lerp_are_clamped_and_monotonic() {
    assert_eq!(chrome_opacity(0.), 0.);
    assert_eq!(chrome_opacity(0.15), 0.);
    assert!(chrome_opacity(0.5) > 0. && chrome_opacity(0.5) < 1.);
    assert_eq!(chrome_opacity(1.), 1.);

    assert_eq!(lerp_height(100., 500., 0.), 100.);
    assert_eq!(lerp_height(100., 500., 0.5), 300.);
    assert_eq!(lerp_height(100., 500., 1.), 500.);
    // Expanded never shrinks below collapsed.
    assert_eq!(lerp_height(200., 100., 0.5), 200.);
}

#[test]
fn folding_after_multiline_edits_targets_updated_collapsed_height() {
    let start = Instant::now();
    let mut editor = LongForm::default();
    editor.body_height().set(800.);
    editor.transcript_height().set(660.);
    // Before opening: 1-line field (22px) inside 96px composer -> 74px fixed chrome.
    editor.collapsed_height().set(96.);
    editor.collapsed_field_height().set(22.);

    editor.set_open(true, start, true);
    let expanded = editor.expanded_height().get();
    assert!(expanded > 500., "expanded={expanded}");

    // User writes 6 lines (132px field) before folding -> target collapsed = 74 + 132 = 206px.
    editor.adjust_collapsed_height(132.);
    editor.set_open(false, start, false);
    let near_end = editor
        .animated_height(0.01)
        .expect("height near end of close");
    assert!(
        (near_end - lerp_height(206., expanded, 0.01)).abs() < 0.01,
        "close targets updated multiline height: {near_end}"
    );

    // Submitting clears back to 1 line (22px) -> target collapsed returns to 96px.
    editor.adjust_collapsed_height(22.);
    let empty_end = editor
        .animated_height(0.01)
        .expect("height near end of submit close");
    assert!(
        (empty_end - lerp_height(96., expanded, 0.01)).abs() < 0.01,
        "submit close targets 1-line height: {empty_end}"
    );
}

#[test]
fn reversing_an_unfinished_fold_after_multiline_edits_does_not_jump() {
    let start = Instant::now();
    let mut editor = LongForm::default();
    editor.body_height().set(800.);
    editor.transcript_height().set(660.);
    editor.collapsed_height().set(96.);
    editor.collapsed_field_height().set(22.);

    // Open and settle at the original expanded height (96 + 660 - 800 * 0.22 = 580).
    editor.set_open(true, start, true);
    let expanded = editor.expanded_height().get();
    assert!((expanded - 580.).abs() < 0.01, "expanded={expanded}");

    // Edit to 6 lines before folding: collapsed updates to 206 while transcript_height
    // still holds the pre-expansion 660px measurement.
    editor.adjust_collapsed_height(132.);
    editor.set_open(false, start, false);

    let mid = start + motion::LEAVE / 2;
    let shown_before = editor.shown_raw(mid);
    let height_before = editor.animated_height(shown_before).unwrap();

    // Reverse back open mid-fold: must keep `expanded` = 580 (not recompute 206+660-176=690).
    editor.set_open(true, mid, false);
    assert!(
        (editor.expanded_height().get() - expanded).abs() < 0.01,
        "expanded jumped to {}",
        editor.expanded_height().get()
    );
    let height_after = editor.animated_height(editor.shown_raw(mid)).unwrap();
    assert!(
        (height_after - height_before).abs() < 1.,
        "height jumped on reversal: {height_before} -> {height_after}"
    );
}
