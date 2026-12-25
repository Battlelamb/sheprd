//! A press in another chat gives its composer or reader the keyboard
//! while Herdr still names the old pane focused (#1655, #1712).

use super::*;
use crate::{
    SheprdWindow,
    chat::{Route, Surface, Target, chats::ChatPane, tests::overlay},
    multiline_input::MultilineInput,
    sidebar::layout_tests::full_draw,
    state::SurfaceActivation,
    window::MockPeer,
};
use gpui::{
    AppContext, Bounds, Context, Entity, EntityInputHandler, Focusable, Modifiers, TestAppContext,
    VisualTestContext, Window, px, size,
};
use sheprd_client::ConnectTarget;

fn target(pane: &str, endpoint: &str) -> Target {
    Target {
        endpoint: endpoint.parse().unwrap(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    }
}

/// Two chats side by side, Herdr's focus on the left one.
fn open(cx: &mut TestAppContext) -> (Entity<SheprdWindow>, MockPeer, &mut VisualTestContext) {
    let (view, peer, cx) = overlay::open(cx, ConnectTarget::Local);
    cx.simulate_resize(size(px(1600.), px(860.)));
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    super::selection::acknowledge_size(&view, cx);
    view.update(cx, |view, cx| {
        let targets = vec![
            target("w1:p1", "0123456789abcdef0123456789abcdef"),
            target("w1:p2", "fedcba9876543210fedcba9876543210"),
        ];
        view.chats
            .reconcile(targets, Instant::now(), &mut |_, _, _| Err(Error::Closed));
        for pane in view.chats.panes_mut() {
            pane.session.receive(welcome()).unwrap();
            pane.session
                .receive(snapshot(cursor(1, 0), vec![agent(1, "Reply")]))
                .unwrap();
            pane.text_focus = Some(cx.focus_handle());
        }
        let surface = Arc::make_mut(view.live.surface.as_mut().unwrap());
        let first = &mut surface.panes[0];
        first.rect.width /= 2;
        first.inner_rect = first.rect;
        let mut second = first.clone();
        second.pane_id = "w1:p2".into();
        second.focused = false;
        second.rect.x = first.rect.width;
        second.inner_rect = second.rect;
        surface.panes.push(second);
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        snapshot.focused_pane_id = Some("w1:p1".into());
    });
    (view, peer, cx)
}

#[gpui::test]
fn clicking_the_field_activates_its_pane_and_keeps_the_caret(cx: &mut TestAppContext) {
    for terminal in [false, true] {
        let (view, _peer, cx) = open(cx);
        let (composer, caret) = cx.update(|window, cx| {
            let input = view.update(cx, |view, cx| {
                if terminal {
                    view.chats.set_raw("w1:p1", true);
                    window.focus(&view.focus, cx);
                } else {
                    let left = cx.new(MultilineInput::new);
                    window.focus(&left.focus_handle(cx), cx);
                    view.chats.pane_mut("w1:p1").unwrap().composer = Some(left);
                }
                let input = cx.new(MultilineInput::new);
                input.update(cx, |input, cx| input.set_text_at("drft", 0, cx));
                view.chats.pane_mut("w1:p2").unwrap().composer = Some(input.clone());
                // Queue focus changes behind the same barrier as a live daemon.
                view.live.supports_surface = true;
                *view.endpoints[0].connection.inbox.lock().unwrap() = view.live.clone();
                input
            });
            full_draw(window, cx).clear(cx);
            assert!(view.read(cx).input_ready());
            // Use the right field's painted caret, even with two composers.
            let caret = input.update(cx, |input, cx| {
                input
                    .bounds_for_range(2..2, Bounds::default(), window, cx)
                    .unwrap()
            });
            (input, caret)
        });

        cx.simulate_click(caret.center(), Modifiers::default());
        cx.update(|window, cx| {
            assert_eq!(
                view.read(cx).live.activation.as_ref().unwrap().focus,
                Some(crate::NavigationTarget::Pane("w1:p2".into()))
            );
            view.update(cx, |view, cx| view.follow_chat_focus(window, cx));
            assert!(composer.read(cx).focus.is_focused(window));
        });
        cx.simulate_input("a");
        assert_eq!(
            composer.read_with(cx, |input, _| input.text().to_owned()),
            "draft"
        );
    }
}

/// The keyboard on `pane`'s transcript, and a focus change to it in flight.
fn read_in(
    view: &mut SheprdWindow,
    pane: &str,
    window: &mut Window,
    cx: &mut Context<SheprdWindow>,
) {
    let focus = view.chats.pane(pane).unwrap().text_focus.clone().unwrap();
    window.focus(&focus, cx);
    view.live.activation = Some(SurfaceActivation {
        request: "focus".into(),
        boot: view.live.snapshot.as_ref().unwrap().boot_id.clone(),
        revision: None,
        failed: false,
        focus: Some(crate::NavigationTarget::Pane(pane.into())),
        active: true,
    });
}

fn reading(view: &SheprdWindow, pane: &str, window: &Window) -> bool {
    view.chats
        .pane(pane)
        .is_some_and(|chat| ChatPane::reading(chat, window))
}

#[gpui::test]
fn a_selection_in_another_chat_keeps_the_keyboard_while_its_focus_lands(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            read_in(view, "w1:p2", window, cx);
            view.follow_chat_focus(window, cx);
            assert!(
                reading(view, "w1:p2", window),
                "Herdr has not answered yet: the reader keeps the keyboard"
            );
            // Once Herdr names the pane focused, its reader is the chat's
            // keyboard target as before (`focused_chat_handle`).
        })
    });
}

#[gpui::test]
fn a_failed_or_other_focus_change_takes_the_keyboard_back(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            read_in(view, "w1:p2", window, cx);
            view.live.activation.as_mut().unwrap().failed = true;
            view.follow_chat_focus(window, cx);
            assert!(!reading(view, "w1:p2", window), "the change failed");

            read_in(view, "w1:p2", window, cx);
            view.live.activation.as_mut().unwrap().focus =
                Some(crate::NavigationTarget::Pane("w1:p1".into()));
            view.follow_chat_focus(window, cx);
            assert!(!reading(view, "w1:p2", window), "headed elsewhere");

            read_in(view, "w1:p2", window, cx);
            view.live.activation = None;
            view.follow_chat_focus(window, cx);
            assert!(!reading(view, "w1:p2", window), "nothing in flight");
        })
    });
}
