#![allow(clippy::unwrap_used)]
use super::{Board, POD_PANEL, RailComponent, RailPanel, RailTone, Row, collect};
use crate::sidebar::layout_tests::{SidebarFixture, fixture_window, full_draw};
use gpui::{AppContext as _, Modifiers, px, size};
use sheprd_chat_protocol::RailBadge;
use std::collections::BTreeMap;

#[test]
fn reports_merge_and_never_route_to_an_unattached_peer() {
    let mut board = Board::default();
    board.fixture();
    let roster = &board.groups["group-1"];
    let rows: Vec<_> = roster.members.values().collect();
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut groups = BTreeMap::new();
    let panel = |a: &Row, b: &Row| RailPanel {
        id: POD_PANEL.into(),
        title: "Pod activity".into(),
        icon: None,
        badge: None,
        below_header: None,
        pinned: false,
        body: vec![RailComponent::Group {
            id: Some(id.clone()),
            title: roster.title.clone(),
            badge: Some(RailBadge {
                text: "Symbol".into(),
                tone: RailTone::Warning,
            }),
            open: true,
            items: vec![a.item.clone(), b.item.clone()],
        }],
    };
    let first = rows[0].chat.as_ref().unwrap();
    let second = rows[1].chat.as_ref().unwrap();
    collect(&mut groups, &panel(rows[0], rows[1]), first);
    assert!(groups[&id].members[&rows[1].item.id].chat.is_none());
    collect(&mut groups, &panel(rows[1], rows[0]), second);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[&id].members.len(), 2);
    for row in rows {
        assert!(groups[&id].members[&row.item.id].chat == row.chat);
    }
}

#[gpui::test]
fn pods_open_filter_fold_and_return_to_traces(cx: &mut gpui::TestAppContext) {
    let (fixture, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = fixture_window(window, cx);
            view.config.sidebar_style.activity_bar = true;
            view.config.show_agents_header = true;
            view
        });
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        SidebarFixture(view)
    });
    let view = cx.update(|_, cx| fixture.read(cx).0.clone());
    cx.simulate_resize(size(px(1000.), px(1100.)));
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("agents-pods").is_none());
    view.update(cx, |view, cx| {
        view.config.features.virtual_pods = true;
        cx.notify();
    });
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    let open = cx.debug_bounds("agents-pods").unwrap();
    cx.simulate_click(open.center(), Modifiers::default());
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("pods-empty").is_some());
    view.update(cx, |view, cx| {
        view.traces.page.as_mut().unwrap().pods.fixture();
        cx.notify();
    });
    for width in [360., 640., 1400.] {
        cx.simulate_resize(size(px(width), px(1200.)));
        cx.update(|window, cx| full_draw(window, cx).clear(cx));
        let section = cx.debug_bounds("pods-section").unwrap();
        for id in [
            "pod-header-group-1",
            "pod-chat-group-1-member-1-0",
            "pods-sessions",
            "pods-filter-2",
        ] {
            let bounds = cx.debug_bounds(id).unwrap();
            assert!(
                bounds.left() >= section.left() && bounds.right() <= section.right(),
                "{id} {bounds:?} in {section:?}"
            );
        }
    }
    for (id, expected, shown) in [
        ("pod-header-group-1", "pod-chat-group-1-member-1-0", false),
        ("pod-header-group-1", "pod-chat-group-1-member-1-0", true),
        ("pods-filter-1", "pod-header-group-3", false),
        ("pods-filter-2", "pod-header-group-1", false),
        ("pods-filter-0", "pod-header-group-1", true),
        ("pods-sessions", "traces-pods", true),
        ("traces-pods", "pods-section", true),
    ] {
        let button = cx.debug_bounds(id).unwrap();
        cx.simulate_click(button.center(), Modifiers::default());
        cx.update(|window, cx| full_draw(window, cx).clear(cx));
        assert_eq!(cx.debug_bounds(expected).is_some(), shown, "{id}");
    }
    view.update(cx, |view, cx| {
        view.config.features.virtual_pods = false;
        view.poll_traces(cx);
    });
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("pods-section").is_none());
    assert!(cx.debug_bounds("traces-pods").is_none());
    assert!(cx.debug_bounds("traces-section").is_some());
}
