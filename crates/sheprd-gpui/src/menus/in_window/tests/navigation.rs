use super::*;

#[gpui::test]
fn shared_action_dispatches_after_dismissal(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_application_menu(Some(0), window, cx);
        })
    });
    draw(cx);
    let about = cx.debug_bounds("application-item-About Sheprd").unwrap();
    cx.simulate_click(about.center(), Modifiers::none());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.menu.page),
        Some(Page::About)
    );
}

#[gpui::test]
fn arrows_skip_separators_and_disabled_actions(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.focus.focus(window, cx);
            view.open_application_menu(Some(2), window, cx);
        })
    });
    draw(cx);
    let (paste, select_all) = view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        let items = &menu.at(0).unwrap().items;
        let index = |action| {
            items
                .iter()
                .position(|item| match item {
                    OwnedMenuItem::Action { os_action, .. } => *os_action == Some(action),
                    _ => false,
                })
                .unwrap()
        };
        let paste = index(OsAction::Paste);
        let select_all = index(OsAction::SelectAll);
        // Only Paste and Select All act on an unselected terminal.
        assert_eq!(
            items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| enabled(item).then_some(i))
                .collect::<Vec<_>>(),
            [paste, select_all]
        );
        assert!(
            items[paste + 1..select_all]
                .iter()
                .any(|item| matches!(item, OwnedMenuItem::Separator))
        );
        assert_eq!(menu.panels[0].selected, Some(paste));
        (paste, select_all)
    });
    for (key, expected) in [("down", select_all), ("up", paste)] {
        cx.simulate_keystrokes(key);
        view.read_with(cx, |view, _| {
            let menu = view.menu.application.as_ref().unwrap();
            assert_eq!(menu.panels[0].selected, Some(expected));
        });
    }
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| {
        assert!(view.read(cx).menu.page.is_none());
        assert!(view.read(cx).focus.is_focused(window));
    });
}

#[gpui::test]
fn nested_layout_menu_preserves_checked_state_and_back_navigation(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_application_menu(Some(3), window, cx);
        })
    });
    draw(cx);
    let layout = cx.debug_bounds("application-item-Layout").unwrap();
    cx.simulate_click(layout.center(), Modifiers::none());
    draw(cx);
    view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        assert_eq!(menu.at(1).unwrap().name.as_ref(), "Layout");
        let checked: Vec<_> = menu
            .at(1)
            .unwrap()
            .items
            .iter()
            .filter_map(|item| match item {
                OwnedMenuItem::Action {
                    action,
                    checked: true,
                    ..
                } => Some(
                    action
                        .as_any()
                        .downcast_ref::<crate::actions::SetLayout>()
                        .unwrap()
                        .mode,
                ),
                _ => None,
            })
            .collect();
        assert_eq!(checked, vec![view.config.layout.mode]);
    });
    cx.simulate_keystrokes("left");
    view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        assert_eq!(menu.heading, Some(3));
        assert_eq!(menu.panels.len(), 1);
        assert!(matches!(
            menu.at(0).unwrap().items[menu.panels[0].selected.unwrap()],
            OwnedMenuItem::Submenu(_)
        ));
    });
    cx.simulate_keystrokes("left");
    assert_eq!(
        view.read_with(cx, |view, _| view
            .menu
            .application
            .as_ref()
            .unwrap()
            .heading),
        Some(2)
    );
}

#[gpui::test]
fn app_wide_actions_such_as_quit_stay_enabled(cx: &mut TestAppContext) {
    let quits = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let quits = quits.clone();
        cx.on_action(move |_: &crate::Quit, _| quits.set(quits.get() + 1));
    });
    let (view, cx) = window(cx);
    draw(cx);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.open_application_menu(Some(0), window, cx);
        })
    });
    draw(cx);
    view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        let quit = menu
            .at(0)
            .unwrap()
            .items
            .iter()
            .position(
                |item| matches!(item, OwnedMenuItem::Action { name, .. } if name == "Quit Sheprd"),
            )
            .unwrap();
        assert!(enabled(&menu.at(0).unwrap().items[quit]));
    });
    let item = cx.debug_bounds("application-item-Quit Sheprd").unwrap();
    cx.simulate_click(item.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(quits.get(), 1);
}
