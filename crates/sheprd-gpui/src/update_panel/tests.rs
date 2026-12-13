mod en_xa;

use crate::{
    SheprdWindow,
    sidebar::layout_tests::{fixture_window, full_draw},
};
use gpui::{Entity, TestAppContext, VisualTestContext};

/// Interact with the real auxiliary window after the asynchronous open.
#[allow(clippy::expect_used)]
pub(crate) fn test_window(
    view: &Entity<SheprdWindow>,
    main: &mut VisualTestContext,
) -> &'static mut VisualTestContext {
    main.run_until_parked();
    let handle = main
        .update(|_, cx| view.read(cx).update_window.handle())
        .expect("App Updates opened");
    let cx = VisualTestContext::from_window(handle.into(), main).into_mut();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    cx
}

pub(crate) fn update_fixture(
    cx: &mut TestAppContext,
) -> (Entity<SheprdWindow>, &'static mut VisualTestContext) {
    let (view, main) = cx.add_window_view(|window, cx| {
        crate::bind_keys(cx);
        fixture_window(window, cx)
    });
    main.update(|window, cx| view.update(cx, |view, cx| view.open_app_update(false, window, cx)));
    let updates = test_window(&view, main);
    (view, updates)
}

#[gpui::test]
fn scripted_requests_cannot_raise_or_replace_app_updates(cx: &mut TestAppContext) {
    let (view, main) = cx.add_window_view(fixture_window);
    main.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.request_update_confirmation(window, cx));
            assert!(view.update_window.handle().is_none());
            assert!(!view.request_update_confirmation(window, cx));
        });
    });
    let updates = test_window(&view, main);
    main.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.update_window.guarded);
            assert!(!view.request_update_confirmation(window, cx));
            view.open_app_update(true, window, cx);
            assert!(!view.request_update_confirmation(window, cx));
            assert!(!view.update_window.guarded);
            assert!(view.update_window.preview.is_some());
        });
    });
    main.run_until_parked();
    updates.simulate_keystrokes("escape");
    main.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.request_update_confirmation(window, cx));
        });
    });
    test_window(&view, main).simulate_keystrokes("escape");
}

#[gpui::test]
fn updates_leave_the_workspace_usable_and_reopen_in_place(cx: &mut TestAppContext) {
    let (view, main) = cx.add_window_view(fixture_window);
    let open = |main: &mut VisualTestContext| {
        main.update(|window, cx| {
            view.update(cx, |view, cx| view.open_app_update(false, window, cx));
            full_draw(window, cx).clear(cx);
        });
        test_window(&view, main)
    };
    let updates = open(main);
    assert!(main.debug_bounds("app-update-panel").is_none());
    assert!(updates.debug_bounds("app-update-panel").is_some());
    let first = updates.update(|window, _| window.window_handle());
    view.update(main, |view, _| {
        view.update_window.reader.selected = Some("20261211.131".into());
    });
    let updates = open(main);
    assert_eq!(first, updates.update(|window, _| window.window_handle()));

    main.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.menu.page.is_none());
            assert_eq!(
                view.update_window.reader.selected.as_deref(),
                Some("20261211.131")
            );
            view.open_about(window, cx);
        });
        full_draw(window, cx).clear(cx);
    });
    assert!(main.debug_bounds("about").is_some());
    updates.simulate_keystrokes("escape");
    main.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.menu.page, Some(crate::menu::Page::About));
        assert!(!view.update_window.is_open());
    });
}
