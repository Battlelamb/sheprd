use super::*;

fn hover(cx: &mut VisualTestContext, row: &'static str) {
    let position = cx.debug_bounds(row).unwrap().center();
    cx.simulate_mouse_move(position, None, Modifiers::none());
    draw(cx);
}

fn click(cx: &mut VisualTestContext, row: &'static str) {
    let position = cx.debug_bounds(row).unwrap().center();
    cx.simulate_click(position, Modifiers::none());
    draw(cx);
}

#[gpui::test]
fn hover_previews_children_and_switches_siblings_without_moving_the_parent(
    cx: &mut TestAppContext,
) {
    let (view, cx) = window(cx);
    cx.simulate_resize(size(px(1200.), px(700.)));
    draw(cx);
    click(cx, "application-menu-View");
    let root = cx.debug_bounds("application-menu-panel").unwrap();
    let row = cx.debug_bounds("application-item-Layout").unwrap();
    hover(cx, "application-item-Layout");
    let child = cx.debug_bounds("application-menu-panel-1").unwrap();
    assert!((child.left() - root.right()).abs() <= px(2.));
    assert!((child.top() - row.top() + px(6.)).abs() <= px(1.));
    assert!(cx.debug_bounds("application-menu-back").is_none());
    assert!(cx.debug_bounds("application-item-Normal Rounded").is_some());
    hover(cx, "application-item-Tab Layout");
    assert_eq!(cx.debug_bounds("application-menu-panel"), Some(root));
    view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        assert_eq!(menu.at(1).unwrap().name.as_ref(), "Tab Layout");
        assert_eq!(menu.active, 0);
        assert_eq!(menu.panels[1].selected, None);
    });
    cx.simulate_keystrokes("right");
    draw(cx);
    view.read_with(cx, |view, _| {
        let menu = view.menu.application.as_ref().unwrap();
        assert_eq!(menu.active, 1);
        assert!(menu.panels[1].selected.is_some());
    });
    cx.simulate_keystrokes("left");
    draw(cx);
    assert!(cx.debug_bounds("application-menu-panel-1").is_none());
    hover(cx, "application-item-Layout");
    hover(cx, "application-item-Devices Overview");
    assert!(cx.debug_bounds("application-menu-panel-1").is_none());
    hover(cx, "application-item-Layout");
    click(cx, "application-item-Increase Font Size");
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(view.menu.page.is_none());
        assert!(view.config.terminal.size > view.configured_terminal_size);
    });
}

#[gpui::test]
fn compact_bar_keeps_three_levels_visible_and_dispatches_the_child(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    cx.simulate_resize(size(px(360.), px(300.)));
    draw(cx);
    click(cx, "application-menu-Menu");
    hover(cx, "application-item-View");
    hover(cx, "application-item-Layout");
    let root = cx.debug_bounds("application-menu-panel").unwrap();
    let view_menu = cx.debug_bounds("application-menu-panel-1").unwrap();
    let layout = cx.debug_bounds("application-menu-panel-2").unwrap();
    assert!(view_menu.left() >= root.right() - px(2.));
    assert!(layout.left() >= view_menu.right() - px(2.));
    assert!(layout.right() <= px(360.) && layout.bottom() <= px(300.));
    view.read_with(cx, |view, _| {
        let crate::menu::Cover::Panel(cover) = view.menu.cover.get() else {
            panic!()
        };
        assert!(cover.contains(&root.center()) && cover.contains(&layout.center()));
    });
    hover(cx, "application-item-Sheprd");
    click(cx, "application-item-About Sheprd");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.menu.page),
        Some(Page::About)
    );
}

#[gpui::test]
fn right_edge_submenu_flips_left(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    click(cx, "application-menu-Help");
    hover(cx, "application-item-Try the Demo");
    let root = cx.debug_bounds("application-menu-panel").unwrap();
    let child = cx.debug_bounds("application-menu-panel-1").unwrap();
    assert!(child.right() <= root.left() + px(2.), "{root:?} {child:?}");
    assert!(child.left() >= px(0.));
}

#[test]
fn diagonal_travel_is_protected_only_toward_the_child() {
    let b = Bounds::new(point(px(200.), px(40.)), size(px(120.), px(240.)));
    let from = point(px(100.), px(60.));
    assert!(towards_child(from, point(px(130.), px(90.)), b));
    assert!(towards_child(
        point(px(420.), px(60.)),
        point(px(390.), px(90.)),
        b
    ));
    assert!(!towards_child(from, point(px(100.), px(90.)), b));
    assert!(!towards_child(from, point(px(90.), px(90.)), b));
    assert!(!towards_child(from, point(px(130.), px(30.)), b));
}

#[gpui::test]
fn a_center_heading_limits_the_child_to_one_side(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    cx.simulate_resize(size(px(700.), px(480.)));
    draw(cx);
    click(cx, "application-menu-Workspace");
    hover(cx, "application-item-Focus Workspace");
    let root = cx.debug_bounds("application-menu-panel").unwrap();
    let child = cx.debug_bounds("application-menu-panel-1").unwrap();
    assert!(
        child.right() <= root.left() + px(2.) || child.left() >= root.right() - px(2.),
        "{root:?} {child:?}"
    );
    assert!(child.left() >= px(0.) && child.right() <= px(700.));
}

#[gpui::test]
fn a_hosts_extra_heading_uses_the_hosts_actions(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    cx.update(|_, cx| {
        cx.set_global(crate::menus::HostMenus(Rc::new(|cx| {
            let mut menus = crate::menus::bar(cx);
            menus.insert(
                1,
                Menu::new("Developer").items([MenuItem::action(
                    "Inspect",
                    crate::RunCommand {
                        command: Command::About,
                    },
                )]),
            );
            cx.set_menus(menus);
        })));
        crate::menus::install(cx);
    });
    cx.simulate_resize(size(px(1200.), px(600.)));
    draw(cx);
    click(cx, "application-menu-Developer");
    click(cx, "application-item-Inspect");
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.menu.page),
        Some(Page::About)
    );
}

#[gpui::test]
fn scrolling_the_parent_does_not_leave_a_detached_child(cx: &mut TestAppContext) {
    let (_, cx) = window(cx);
    cx.simulate_resize(size(px(360.), px(260.)));
    draw(cx);
    click(cx, "application-menu-Menu");
    hover(cx, "application-item-View");
    assert!(cx.debug_bounds("application-menu-panel-1").is_some());
    let position = cx.debug_bounds("application-item-View").unwrap().center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
        ..Default::default()
    });
    draw(cx);
    assert!(cx.debug_bounds("application-menu-panel-1").is_none());
    let root = cx.debug_bounds("application-menu-panel").unwrap();
    let last = cx.debug_bounds("application-item-Help").unwrap();
    assert!(root.contains(&last.center()));
}

#[gpui::test]
fn f10_from_a_host_field_restores_that_field_after_the_cascade(cx: &mut TestAppContext) {
    struct Host(Entity<SheprdWindow>, FocusHandle);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(div().track_focus(&self.1))
                .child(self.0.clone())
        }
    }

    let (host, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| fixture_window(window, cx));
        let field = cx.focus_handle();
        field.focus(window, cx);
        Host(view, field)
    });
    cx.simulate_resize(size(px(360.), px(400.)));
    draw(cx);
    cx.simulate_keystrokes("f10");
    draw(cx);
    cx.simulate_keystrokes("right");
    draw(cx);
    assert!(cx.debug_bounds("application-menu-panel-1").is_some());
    cx.simulate_keystrokes("f10");
    draw(cx);
    cx.update(|window, cx| assert!(host.read(cx).1.is_focused(window)));
}
