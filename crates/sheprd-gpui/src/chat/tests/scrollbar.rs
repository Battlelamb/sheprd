//! The chat's scrollbar: a thumb along the entries' right edge once they run
//! past it, at the bottom while the list sits at its end, and dragging it up
//! scrolls the conversation and stops following the reply.

use super::{
    overlay::{attach_with, open},
    *,
};
use crate::{SheprdWindow, window::MockPeer};
use gpui::{Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext, point, px};
use sheprd_client::ConnectTarget;

fn redraw(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

fn behind(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> f32 {
    view.read_with(cx, |view, _| {
        let list = &view.chats.pane("w1:p1").unwrap().list;
        f32::from(list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y)
    })
}

fn opened(view: &Entity<SheprdWindow>, count: u64, cx: &mut VisualTestContext) -> (Program, Peer) {
    let program = Program::new();
    let entries = (1..=count)
        .map(|id| agent(id, "A line of an earlier reply."))
        .collect();
    let stream = attach_with(view, &program, snapshot(cursor(1, 0), entries), cx);
    redraw(view, cx);
    redraw(view, cx);
    (program, stream)
}

fn setup(cx: &mut TestAppContext) -> (Entity<SheprdWindow>, MockPeer, &mut VisualTestContext) {
    open(cx, ConnectTarget::Local)
}

#[gpui::test]
fn a_short_chat_draws_no_thumb(cx: &mut TestAppContext) {
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 1, cx);
    assert!(cx.debug_bounds("chat-thumb").is_none());
}

#[gpui::test]
fn a_long_chat_draws_the_thumb_at_the_bottom_right(cx: &mut TestAppContext) {
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    let chat = cx.debug_bounds("chat-view").unwrap();
    let thumb = cx
        .debug_bounds("chat-thumb")
        .expect("a long chat shows a thumb");
    assert!(thumb.size.height < chat.size.height);
    assert!(
        (chat.right() - thumb.right()).abs() < px(24.),
        "along the right edge: {thumb:?} in {chat:?}"
    );
    // At the end, the thumb rests at the bottom of its track, which runs
    // past the entries, beside the composer, to the foot of the pane.
    let list = view.read_with(cx, |view, _| {
        view.chats.pane("w1:p1").unwrap().list.viewport_bounds()
    });
    let track = cx.debug_bounds("chat-scroll-w1:p1-track").unwrap();
    assert!(
        (track.top() - list.top()).abs() < px(1.),
        "from the entries' top: {track:?} by {list:?}"
    );
    assert!(
        track.bottom() > list.bottom() + px(20.),
        "past the entries: {track:?} by {list:?}"
    );
    assert!(
        (chat.bottom() - track.bottom()).abs() < px(8.),
        "to the pane's foot: {track:?} in {chat:?}"
    );
    assert!(
        (track.bottom() - thumb.bottom()).abs() < px(2.),
        "at the bottom: {thumb:?} in {track:?}"
    );
    // Grabbable across the whole band, though it draws slimmer.
    assert_eq!(thumb.size.width, px(16.));
}

#[gpui::test]
fn dragging_the_thumb_up_scrolls_and_stops_following(cx: &mut TestAppContext) {
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    assert!(behind(&view, cx) <= 1.);
    let thumb = cx.debug_bounds("chat-thumb").unwrap();
    let from = thumb.center();
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        point(from.x, from.y - px(10.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(
        point(from.x, from.y - px(120.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_up(
        point(from.x, from.y - px(120.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert!(behind(&view, cx) > 100., "the drag scrolled up");
    assert!(view.read_with(cx, |view, _| {
        view.chats.pane("w1:p1").unwrap().glide.stopped()
    }));
    assert!(cx.debug_bounds("chat-jump").is_some());
}

#[gpui::test]
fn the_thumb_widens_as_the_pointer_nears_the_edge(cx: &mut TestAppContext) {
    // Check settled geometry without waiting for the hover animation.
    cx.update(|cx| cx.set_reduce_motion(true));
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    let pill = |cx: &mut VisualTestContext| cx.debug_bounds("chat-scroll-w1:p1-pill").unwrap();
    assert_eq!(pill(cx).size.width, px(6.));
    // Anywhere along the edge's band, not only on the thumb.
    let track = cx.debug_bounds("chat-scroll-w1:p1-track").unwrap();
    let thumb = cx.debug_bounds("chat-thumb").unwrap();
    cx.simulate_mouse_move(
        point(track.center().x, thumb.top() - px(40.)),
        None,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(12.));
    // The grip blocks the track beneath it, but the thumb stays wide.
    let from = thumb.center();
    cx.simulate_mouse_move(from, None, Modifiers::none());
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(12.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    let outside = point(track.left() - px(80.), from.y);
    cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(12.));
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
    // Away from the edge, it slims back down.
    cx.simulate_mouse_move(
        point(track.left() - px(80.), thumb.top()),
        None,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(6.));
}

#[gpui::test]
fn the_thumb_eases_wider_and_back_across_frames(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(false));
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    let pill = |cx: &mut VisualTestContext| cx.debug_bounds("chat-scroll-w1:p1-pill").unwrap();
    // Tests have no frame loop, and GPUI's frame pacing may hold a frame it
    // was asked for, so draw each frame directly after delivering what the
    // scrollbar requested. Frames read the real clock: allow a loaded runner
    // time, and check the width only moves toward `to`.
    let settle = |to: Pixels, cx: &mut VisualTestContext| {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = vec![pill(cx).size.width];
        loop {
            let last = seen[seen.len() - 1];
            if last == to || Instant::now() > deadline {
                return (last, seen);
            }
            std::thread::sleep(Duration::from_millis(10));
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.refresh();
                window.draw(cx).clear(cx);
            });
            cx.run_until_parked();
            let width = pill(cx).size.width;
            let thumb = cx
                .debug_bounds("chat-thumb")
                .map(|b| (b.top(), b.size.height));
            let renders =
                crate::scrollbar::LAST.with(|last| std::mem::take(&mut *last.borrow_mut()));
            eprintln!(
                "DIAG {width:?} thumb={thumb:?} renders={renders:?} at {:?}",
                Instant::now()
            );
            assert!(
                (to - width).abs() <= (to - last).abs(),
                "moved away from {to:?}: {seen:?} then {width:?}"
            );
            if width != last {
                seen.push(width);
            }
        }
    };
    assert_eq!(pill(cx).size.width, px(6.));
    let track = cx.debug_bounds("chat-scroll-w1:p1-track").unwrap();
    let thumb = cx.debug_bounds("chat-thumb").unwrap();
    // Hovering starts the animation from the slim thumb rather than
    // jumping to the wide one.
    cx.simulate_mouse_move(
        point(track.center().x, thumb.top() - px(40.)),
        None,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert!(pill(cx).size.width < px(12.), "{:?}", pill(cx));
    // Later frames keep the state and finish wide.
    let (wide, seen) = settle(px(12.), cx);
    assert_eq!(wide, px(12.), "widths drawn: {seen:?}");
    // Leaving eases back from the wide thumb.
    cx.simulate_mouse_move(
        point(track.left() - px(80.), thumb.top()),
        None,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert!(pill(cx).size.width > px(6.), "{:?}", pill(cx));
    let (slim, seen) = settle(px(6.), cx);
    assert_eq!(slim, px(6.), "widths drawn: {seen:?}");
}

fn configure(view: &Entity<SheprdWindow>, width: i64, grab: i64, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| {
        let mut config = view.config.clone();
        config.power.still_motion = crate::config::StillMotion::Always;
        config.scrollbar_width = toml::Value::Integer(width).try_into().unwrap();
        config.scrollbar_grab_width = toml::Value::Integer(grab).try_into().unwrap();
        let theme = view.theme.clone();
        view.load_gui_config_with(move || Ok((config, theme)), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn changing_scrollbar_width_keeps_the_grab_area(cx: &mut TestAppContext) {
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    let pill = |cx: &mut VisualTestContext| cx.debug_bounds("chat-scroll-w1:p1-pill").unwrap();
    let thumb = cx.debug_bounds("chat-thumb").unwrap();
    configure(&view, 4, 16, cx);
    assert_eq!(pill(cx).size.width, px(4.));
    cx.simulate_mouse_move(thumb.center(), None, Modifiers::none());
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(8.));
    configure(&view, 10, 16, cx);
    assert_eq!(pill(cx).size.width, px(12.));
    cx.simulate_mouse_move(
        point(thumb.left() - px(40.), thumb.top()),
        None,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(10.));
    assert_eq!(cx.debug_bounds("chat-thumb").unwrap(), thumb);
}

#[gpui::test]
fn the_grab_width_controls_hover_and_drag_without_moving_the_pill(cx: &mut TestAppContext) {
    let (view, _peer, cx) = setup(cx);
    let _chat = opened(&view, 40, cx);
    let pill = |cx: &mut VisualTestContext| cx.debug_bounds("chat-scroll-w1:p1-pill").unwrap();
    let thumb = |cx: &mut VisualTestContext| cx.debug_bounds("chat-thumb").unwrap();
    let track = |cx: &mut VisualTestContext| cx.debug_bounds("chat-scroll-w1:p1-track").unwrap();
    let rest = pill(cx);
    let right = track(cx).right();

    // A smaller target must still cover the 12 px hover thumb and its inset.
    configure(&view, 6, 8, cx);
    assert_eq!(thumb(cx).size.width, px(14.));
    configure(&view, 3, 8, cx);
    assert_eq!(thumb(cx).size.width, px(8.));
    configure(&view, 6, 32, cx);
    assert_eq!(thumb(cx).size.width, px(32.));
    assert_eq!(track(cx).size.width, px(32.));
    assert_eq!(track(cx).right(), right);
    assert_eq!(pill(cx), rest);

    // Hover and then drag from the extra space outside the default 16 px.
    let x = right - px(30.);
    let above = point(x, thumb(cx).top() - px(40.));
    cx.simulate_mouse_move(above, None, Modifiers::none());
    redraw(&view, cx);
    assert_eq!(pill(cx).size.width, px(12.));
    let from = point(x, thumb(cx).center().y);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for delta in [10., 120.] {
        cx.simulate_mouse_move(
            point(x, from.y - px(delta)),
            MouseButton::Left,
            Modifiers::none(),
        );
    }
    cx.simulate_mouse_up(
        point(x, from.y - px(120.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    redraw(&view, cx);
    assert!(behind(&view, cx) > 100.);
}
