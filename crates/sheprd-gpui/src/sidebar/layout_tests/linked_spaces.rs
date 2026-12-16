use super::*;

#[gpui::test]
fn two_keepers_show_adjacent_linked_rows_with_marks_in_each_layout(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        let local = snapshot(6);
        let mut peer = crate::session_model::of_snapshot(&local)
            .workspaces
            .remove(4);
        peer.id = "foo".into();
        peer.label = "foo".into();
        peer.custom_label = true;
        peer.keeper = sheprd_session::Keeper::App;
        view.live.snapshot = Some(Arc::new(local));
        view.live.status = crate::state::ConnectionStatus::Connected;
        view.set_core_session_for_test(sheprd_session::Session {
            workspaces: vec![peer],
            ..Default::default()
        });
        view.sidebar_width = Some(320.);
        view
    });
    cx.simulate_resize(size(px(900.), px(1200.)));
    for mode in crate::config::LayoutMode::ALL
        .into_iter()
        .filter(|m| m.lists_workspaces())
    {
        view.update(cx, |view, cx| {
            view.config.layout.mode = mode;
            cx.notify();
        });
        cx.update(|window, cx| full_draw(window, cx).clear(cx));
        let head = cx.debug_bounds("row-sidebar-child").unwrap();
        let peer = cx.debug_bounds("row-foo").unwrap();
        let next = cx
            .debug_bounds("row-sidebar-child-with-a-long-readable-branch-name")
            .unwrap();
        assert!(
            head.top() < peer.top() && peer.top() < next.top(),
            "{mode:?}"
        );
        for (row, selector) in [
            (head, "shared-checkout-sidebar-child"),
            (peer, "shared-checkout-foo"),
        ] {
            let mark = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{mode:?} missing {selector}"));
            assert!(
                row.contains(&mark.origin) && mark.right() <= row.right(),
                "{mode:?}"
            );
        }
    }
}
