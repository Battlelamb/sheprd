//! The keys and reuse the Add Device window shares with the main window's
//! dialogs: held or modified Enter confirms nothing, F6 reaches the
//! confirmation button, and one window serves every main window.

use super::super::add_device::{Offer, Setup, Step};
use super::super::setup::Request;
use super::{Page, SheprdWindow, is_open as add_device_window_open};
use crate::sidebar::layout_tests::{fixture_window, full_draw};
use gpui::{Entity, KeyDownEvent, Keystroke, TestAppContext, VisualTestContext};

fn open(
    cx: &mut TestAppContext,
) -> (
    Entity<SheprdWindow>,
    &mut VisualTestContext,
    &'static mut VisualTestContext,
) {
    let (view, main) = cx.add_window_view(fixture_window);
    main.update(|window, cx| view.update(cx, |view, cx| view.open_add_device(window, cx)));
    let add = crate::menu::devices::add_device_test_window(&view, main);
    (view, main, add)
}

fn enter(held: bool, keys: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(keys).unwrap(),
        is_held: held,
        prefer_character_input: false,
    }
}

fn confirming(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| {
        matches!(
            view.read(cx)
                .menu
                .add
                .device_setup
                .as_ref()
                .map(|setup| &setup.step),
            Some(Step::Confirm(..))
        )
    })
}

#[gpui::test]
fn a_held_or_modified_enter_approves_no_setup(cx: &mut TestAppContext) {
    let (view, main, add) = open(cx);
    add.update(|window, cx| {
        view.update(cx, |view, cx| {
            let request = Request::new("dev@box", "Box", "").unwrap();
            let mut setup = Setup::fixture(Step::Confirm(request, Offer::Install), cx);
            std::mem::swap(
                &mut setup.fields,
                &mut view.menu.add.device_setup.as_mut().unwrap().fields,
            );
            view.menu.add.device_setup = Some(setup);
            let focus = view.menu.add.focus.clone();
            window.focus(&focus, cx);
        })
    });
    add.update(|window, cx| full_draw(window, cx).clear(cx));
    // Held from the step before, or with a modifier: neither installs.
    add.simulate_event(enter(true, "enter"));
    assert!(confirming(&view, main));
    add.simulate_event(enter(false, "shift-enter"));
    assert!(confirming(&view, main));
}

#[gpui::test]
fn f6_reaches_the_pair_button_a_script_offered(cx: &mut TestAppContext) {
    let (view, main) = cx.add_window_view(fixture_window);
    main.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Session {
                name: "default".into(),
                development: false,
            };
            assert!(view.open_pairing_link("sheprd-pair:abc", window, cx));
        })
    });
    let add = crate::menu::devices::add_device_test_window(&view, main);
    add.update(|window, cx| {
        let focus = view.read(cx).menu.add.focus.clone();
        window.focus(&focus, cx);
        full_draw(window, cx).clear(cx);
    });
    add.simulate_keystrokes("f6");
    add.update(|window, cx| {
        assert!(view.read(cx).menu.add.confirm_focus.is_focused(window));
    });
}

#[gpui::test]
fn every_main_window_brings_the_one_add_device_window_forward(cx: &mut TestAppContext) {
    let (first, main, add) = open(cx);
    add.simulate_input("dev@box");
    // A second main window, beside the first.
    let handle = main.add_window(fixture_window);
    let second = main.update(|_, cx| handle.update(cx, |_, _, cx| cx.entity()).unwrap());
    let other = &mut VisualTestContext::from_window(handle.into(), main);
    other.update(|window, cx| {
        second.update(cx, |view, cx| {
            view.menu.page = Some(Page::Devices);
            view.reopen_add_device(window, cx);
        })
    });
    other.run_until_parked();
    // Still one Add Device window, the first one's, with its draft.
    assert_eq!(other.windows().len(), 3);
    other.update(|_, cx| {
        assert!(second.read(cx).menu.add.page.is_none());
        assert!(second.read(cx).menu.page.is_none());
        let setup = first.read(cx).menu.add.device_setup.as_ref().unwrap();
        assert_eq!(setup.fields[0].read(cx).text(), "dev@box");
    });
    assert!(main.update(|_, cx| add_device_window_open(&first, cx)));
}

#[gpui::test]
fn bringing_the_window_forward_keeps_the_field_being_edited(cx: &mut TestAppContext) {
    let (view, main, add) = open(cx);
    add.update(|window, cx| {
        let label = view.read(cx).menu.add.device_setup.as_ref().unwrap().fields[1]
            .read(cx)
            .focus
            .clone();
        window.focus(&label, cx);
    });
    main.update(|window, cx| view.update(cx, |view, cx| view.reopen_add_device(window, cx)));
    main.run_until_parked();
    add.simulate_input("Box");
    main.update(|_, cx| {
        let setup = view.read(cx).menu.add.device_setup.as_ref().unwrap();
        assert_eq!(setup.fields[1].read(cx).text(), "Box");
        assert_eq!(setup.fields[0].read(cx).text(), "");
    });
}
