#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

use std::time::{Duration, Instant};

const SHIFT: usize = 1 << 17;
const CONTROL: usize = 1 << 18;
const COMMAND: usize = 1 << 20;
const FUNCTION: usize = 1 << 23;

#[test]
fn fit_rect_letterboxes_the_guest_aspect_ratio() {
    let rect = fit_rect(1000.0, 1000.0, (2000, 1000)).expect("rect");
    assert_eq!(
        rect,
        Rect {
            x: 0.0,
            y: 250.0,
            width: 1000.0,
            height: 500.0
        }
    );
    assert_eq!(fit_rect(0.0, 10.0, (10, 10)), None);
    assert_eq!(fit_rect(10.0, 10.0, (0, 10)), None);
}

#[test]
fn to_guest_flips_y_and_scales_to_guest_pixels() {
    let view = (1000.0, 1000.0);
    let guest = (2000, 1000);
    // Top-left corner of the picture (view y grows upward).
    assert_eq!(to_guest((0.0, 750.0), view, guest), Some((0, 0)));
    // Bottom-right corner clamps to the last pixel.
    assert_eq!(to_guest((1000.0, 250.0), view, guest), Some((1999, 999)));
    assert_eq!(to_guest((500.0, 500.0), view, guest), Some((1000, 500)));
    // Letterbox bands are not on the guest screen.
    assert_eq!(to_guest((500.0, 100.0), view, guest), None);
    assert_eq!(to_guest((500.0, 900.0), view, guest), None);
}

#[test]
fn short_press_clicks_and_long_travel_drags() {
    let click = pointer_release(
        (10.0, 10.0),
        (12.0, 11.0),
        (20, 20),
        (24, 22),
        MachineButton::Left,
        2,
    );
    assert_eq!(
        click,
        AgentRequest::Click {
            x: 24,
            y: 22,
            button: MachineButton::Left,
            count: 2
        }
    );
    let drag = pointer_release(
        (10.0, 10.0),
        (40.0, 10.0),
        (20, 20),
        (80, 20),
        MachineButton::Right,
        1,
    );
    assert_eq!(
        drag,
        AgentRequest::Drag {
            from_x: 20,
            from_y: 20,
            to_x: 80,
            to_y: 20,
            button: MachineButton::Right
        }
    );
    let many = pointer_release(
        (0.0, 0.0),
        (0.0, 0.0),
        (1, 1),
        (1, 1),
        MachineButton::Left,
        7,
    );
    assert!(matches!(many, AgentRequest::Click { count: 3, .. }));
}

#[test]
fn shortcuts_and_special_keys_skip_text_input() {
    assert_eq!(
        direct_key(12, COMMAND),
        Some(AgentRequest::Key {
            key: "q".into(),
            modifiers: vec![MachineModifier::Cmd]
        })
    );
    assert_eq!(
        direct_key(36, 0),
        Some(AgentRequest::Key {
            key: "return".into(),
            modifiers: vec![]
        })
    );
    // AppKit's own function flag on arrows is not forwarded.
    assert_eq!(
        direct_key(123, SHIFT | FUNCTION),
        Some(AgentRequest::Key {
            key: "left".into(),
            modifiers: vec![MachineModifier::Shift]
        })
    );
    assert_eq!(
        direct_key(8, CONTROL),
        Some(AgentRequest::Key {
            key: "c".into(),
            modifiers: vec![MachineModifier::Control]
        })
    );
}

#[test]
fn printable_keys_go_through_text_input() {
    // Letters, shifted or with option (dead keys), and space compose first.
    assert_eq!(direct_key(0, SHIFT), None);
    assert_eq!(direct_key(14, 1 << 19), None);
    assert_eq!(direct_key(49, 0), None);
    // Keys outside the ANSI table too.
    assert_eq!(direct_key(10, 0), None);

    assert_eq!(
        typed_text("é"),
        Some(AgentRequest::Type { text: "é".into() })
    );
    assert_eq!(
        typed_text("日本"),
        Some(AgentRequest::Type {
            text: "日本".into()
        })
    );
    assert_eq!(typed_text(""), None);
    assert_eq!(typed_text("\r"), None);
    assert_eq!(
        named_key(36, 0),
        Some(AgentRequest::Key {
            key: "return".into(),
            modifiers: vec![]
        })
    );
    assert_eq!(named_key(10, 0), None);
}

#[test]
fn drags_released_outside_end_on_the_picture_edge() {
    let view = (1000.0, 1000.0);
    let guest = (2000, 1000);
    assert_eq!(to_guest((1200.0, 500.0), view, guest), None);
    assert_eq!(
        to_guest_clamped((1200.0, 500.0), view, guest),
        Some((1999, 500))
    );
    assert_eq!(to_guest_clamped((-50.0, 900.0), view, guest), Some((0, 0)));
}

fn click(count: u8) -> AgentRequest {
    AgentRequest::Click {
        x: 5,
        y: 6,
        button: MachineButton::Left,
        count,
    }
}

#[test]
fn a_single_click_waits_briefly_then_goes_once() {
    let mut clicks = ClickSequencer::default();
    let t0 = Instant::now();
    let wait = Duration::from_millis(200);
    assert_eq!(clicks.press(1), None);
    assert_eq!(clicks.release(5, 6, MachineButton::Left, 1, t0, wait), None);
    assert_eq!(clicks.tick(t0 + Duration::from_millis(100)), None);
    assert_eq!(clicks.tick(t0 + wait), Some(click(1)));
    assert_eq!(clicks.tick(t0 + wait * 2), None);
}

#[test]
fn a_double_click_is_one_request_of_two_clicks() {
    let mut clicks = ClickSequencer::default();
    let t0 = Instant::now();
    let wait = Duration::from_millis(200);
    clicks.press(1);
    clicks.release(5, 6, MachineButton::Left, 1, t0, wait);
    assert_eq!(clicks.press(2), None);
    assert_eq!(clicks.release(5, 6, MachineButton::Left, 2, t0, wait), None);
    assert_eq!(clicks.tick(t0 + wait), Some(click(2)));
}

#[test]
fn a_late_second_click_adds_exactly_one_click() {
    let mut clicks = ClickSequencer::default();
    let t0 = Instant::now();
    // A long system interval is capped, so the first click goes on its own.
    let wait = Duration::from_secs(2);
    clicks.press(1);
    clicks.release(5, 6, MachineButton::Left, 1, t0, wait);
    assert_eq!(clicks.tick(t0 + MAX_MULTI_CLICK_WAIT), Some(click(1)));
    assert_eq!(clicks.press(2), None);
    assert_eq!(
        clicks.release(5, 6, MachineButton::Left, 2, t0, wait),
        Some(click(1))
    );
}

#[test]
fn a_new_sequence_sends_the_held_click_first() {
    let mut clicks = ClickSequencer::default();
    let t0 = Instant::now();
    let wait = Duration::from_millis(200);
    clicks.press(1);
    clicks.release(5, 6, MachineButton::Left, 1, t0, wait);
    assert_eq!(clicks.press(1), Some(click(1)));
    assert_eq!(clicks.flush(), None);
}

#[test]
fn key_names_match_the_guest_agent_table() {
    assert_eq!(key_name(53), Some("escape"));
    assert_eq!(key_name(126), Some("up"));
    assert_eq!(key_name(76), Some("return"));
    assert_eq!(key_name(52), None);
}

#[test]
fn scroll_accumulates_precise_deltas_into_notches() {
    let mut scroll = ScrollAccumulator::default();
    assert_eq!(scroll.push(0.0, -5.0, true), None);
    assert_eq!(scroll.push(0.0, -8.0, true), Some((0, 1)));
    // The remainder carries over.
    assert_eq!(scroll.push(0.0, -12.0, true), Some((0, 1)));
    assert_eq!(scroll.push(3.0, 0.0, false), Some((-3, 0)));
    assert_eq!(scroll.push(0.0, 10_000.0, false), Some((0, -100)));
    // The excess past the limit is not replayed.
    assert_eq!(scroll.push(0.0, 0.0, false), None);
}

#[test]
fn a_held_click_goes_before_later_keys_and_text() {
    let mut clicks = ClickSequencer::default();
    let t0 = Instant::now();
    clicks.press(1);
    clicks.release(5, 6, MachineButton::Left, 1, t0, Duration::from_millis(200));
    // Hovering keeps waiting for a double-click.
    assert_eq!(clicks.before(&AgentRequest::Move { x: 1, y: 1 }), None);
    // Typing sends the click first, and only once.
    let typed = AgentRequest::Type { text: "a".into() };
    assert_eq!(clicks.before(&typed), Some(click(1)));
    assert_eq!(clicks.before(&typed), None);
    assert_eq!(clicks.tick(t0 + Duration::from_secs(1)), None);
}
