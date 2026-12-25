//! Text an input method is composing in a herdr-core view: drawn at the
//! cursor until it is committed, whether or not the program shows its cursor.

use super::{
    history::{frame, requests, shown},
    worker::until,
};
use crate::core_terminals::CoreTerminalView;
use gpui::{Entity, EntityInputHandler as _, TestAppContext, VisualTestContext, point, px};
use sheprd_backend::{CursorState, History, ScrollMetrics, SurfaceUpdate};
use std::time::Duration;

const DRAWN: &str = "terminal-composition";

/// A view whose program left its cursor at column 4 of the second row.
fn at_cursor(
    cx: &mut TestAppContext,
    visible: bool,
) -> (Entity<CoreTerminalView>, &mut VisualTestContext) {
    let (view, cx, backend) = shown(cx);
    let mut frame = frame(10, 3);
    frame.cursor = Some(CursorState {
        x: 4,
        y: 1,
        visible,
        shape: 0,
    });
    backend.push(vec![SurfaceUpdate::Frame(frame)]);
    until(|| {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.poll(window, cx);
                view.composition_cursor(crate::motion::now()).map(drop)
            })
        })
    });
    (view, cx)
}

fn compose(view: &Entity<CoreTerminalView>, cx: &mut VisualTestContext, text: &str) {
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx)
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn composing_text_is_drawn_until_it_is_committed(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    cx.run_until_parked();
    assert!(cx.debug_bounds(DRAWN).is_none());
    compose(&view, cx, "にほん");
    assert!(cx.debug_bounds(DRAWN).is_some());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.replace_text_in_range(None, "日本", window, cx)
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds(DRAWN).is_none());
}

#[gpui::test]
fn canceling_a_composition_removes_it(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_some());
    compose(&view, cx, "");
    assert!(cx.debug_bounds(DRAWN).is_none());
}

/// Full-screen programs hide the terminal's cursor and draw their own, but
/// leave the hidden one where text goes in.
#[gpui::test]
fn a_hidden_cursor_still_places_the_composition(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, false);
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_some());
    cx.update(|_, cx| {
        let view = view.read(cx);
        let grid = view.bounds().unwrap();
        assert_eq!(
            view.composition_cursor(crate::motion::now())
                .unwrap()
                .origin,
            grid.origin + point(px(4. * 8.5), px(17.))
        );
    });
}

/// The candidate window opens under the clause being converted, not always
/// at the cursor.
#[gpui::test]
fn the_candidate_window_follows_the_converted_clause(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    // Romaji: the headless text system gives CJK glyphs next to no advance.
    compose(&view, cx, "kan");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let cursor = view.composition_cursor(crate::motion::now()).unwrap();
            let mut at = |range| {
                view.bounds_for_range(range, cursor, window, cx)
                    .unwrap()
                    .origin
            };
            assert_eq!(at(0..1), cursor.origin);
            assert!(at(1..2).x > cursor.origin.x);
        })
    });
}

/// Platforms ask for the candidate window's place at the selection the view
/// reports, so that must be the clause the IME gave.
#[gpui::test]
fn the_reported_selection_is_the_converted_clause(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let mut selected = |view: &mut CoreTerminalView, range| {
                view.replace_and_mark_text_in_range(None, "kan", range, window, cx);
                view.selected_text_range(false, window, cx).unwrap().range
            };
            assert_eq!(selected(view, Some(0..1)), 0..1);
            // None given, or one past the text: the caret is at its end.
            assert_eq!(selected(view, None), 3..3);
            assert_eq!(selected(view, Some(2..9)), 3..3);
            assert_eq!(selected(view, Some(0..1)), 0..1);
            view.replace_text_in_range(None, "kan", window, cx);
            let after = view.selected_text_range(false, window, cx).unwrap().range;
            assert_eq!(after, 0..0);
        })
    });
}

/// A composition left behind would stay painted in a pane no longer typed in.
#[gpui::test]
fn losing_the_keyboard_ends_the_composition(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    cx.update(|window, cx| {
        window.activate_window();
        let focus = view.read(cx).focus_handle().clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_some());
    // Another app in front leaves it be.
    cx.deactivate_window();
    assert!(view.read_with(cx, |view, _| view.composing()));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.composing()));
    cx.update(|window, cx| {
        let elsewhere = cx.focus_handle();
        window.focus(&elsewhere, cx);
    });
    cx.run_until_parked();
    assert!(!view.read_with(cx, |view, _| view.composing()));
    assert!(cx.debug_bounds(DRAWN).is_none());
}

/// The cursor is off the screen in the history, so composing goes back to it.
#[gpui::test]
fn composing_in_the_history_returns_to_the_live_screen(cx: &mut TestAppContext) {
    let (view, cx, backend) = shown(cx);
    backend.push(vec![SurfaceUpdate::Scroll {
        metrics: ScrollMetrics {
            offset: 5,
            history: 7,
            rows: 3,
            full: false,
        },
        revision: 4,
    }]);
    until(|| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.poll(window, cx)))
            .then_some(())
    });
    compose(&view, cx, "に");
    let asked = requests(&backend, 1).pop().unwrap();
    assert_eq!(asked, History::ScrollTo { offset: 0 });
    assert!(cx.debug_bounds(DRAWN).is_none());

    // The live screen the terminal answers with has the cursor again.
    let mut live = frame(10, 3);
    live.cursor = Some(CursorState {
        x: 4,
        y: 1,
        visible: true,
        shape: 0,
    });
    backend.push(vec![
        SurfaceUpdate::Frame(live),
        SurfaceUpdate::Scroll {
            metrics: ScrollMetrics {
                offset: 0,
                history: 7,
                rows: 3,
                full: false,
            },
            revision: 4,
        },
    ]);
    let candidates = until(|| {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.poll(window, cx);
                let candidates = view.composition_range(0..1, window, cx)?;
                Some(candidates.origin - view.bounds()?.origin)
            })
        })
    });
    assert_eq!(candidates, point(px(4. * 8.5), px(17.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds(DRAWN).is_some());
}

/// The cells slide into place after a scroll with the composition on the
/// cursor's row all the way. The candidate window, placed once, goes straight
/// to where that row lands.
#[gpui::test]
fn a_composition_slides_with_the_cursor(cx: &mut TestAppContext) {
    let (view, cx, backend) = shown(cx);
    compose(&view, cx, "kan");
    let mut frame = frame(10, 3);
    frame.cursor = Some(CursorState {
        x: 4,
        y: 1,
        visible: true,
        shape: 0,
    });
    backend.push(vec![
        SurfaceUpdate::Frame(frame),
        SurfaceUpdate::Scroll {
            metrics: ScrollMetrics {
                offset: 1,
                history: 7,
                rows: 3,
                full: false,
            },
            revision: 4,
        },
    ]);
    let (sliding, landed) = until(|| {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                // No later than the slide's start, so it is still a whole
                // row up however slow the machine is.
                let started = crate::motion::now();
                view.poll(window, cx);
                let at = |now| {
                    let cursor = view.composition_cursor(now)?.origin;
                    Some(cursor - view.bounds()?.origin)
                };
                let landed = at(started + Duration::from_secs(60))?;
                let candidates = view.composition_range(0..1, window, cx)?.origin;
                assert_eq!(candidates - view.bounds()?.origin, landed);
                Some((at(started)?, landed))
            })
        })
    });
    assert_eq!(sliding, point(px(4. * 8.5), px(0.)));
    assert_eq!(landed, point(px(4. * 8.5), px(17.)));
}

/// A chat over the pane has its own text field.
#[gpui::test]
fn a_covered_pane_draws_no_composition(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    cx.update(|_, cx| view.update(cx, |view, _| view.set_covered(true)));
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_none());
}

/// Copy mode reads keys as commands, so there is nothing to compose.
#[gpui::test]
fn copy_mode_composes_nothing(cx: &mut TestAppContext) {
    let (view, cx) = at_cursor(cx, true);
    cx.update(|window, cx| view.update(cx, |view, cx| view.enter_copy_mode(window, cx)));
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_none());
    cx.update(|window, cx| view.update(cx, |view, cx| view.leave_copy_mode(window, cx)));
    compose(&view, cx, "に");
    assert!(cx.debug_bounds(DRAWN).is_some());
}
