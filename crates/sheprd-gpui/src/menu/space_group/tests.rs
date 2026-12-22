//! Grouping from the sidebar: Move to group and a heading's menu, drawn.
use crate::{
    SheprdWindow,
    menu::{Page, WorkspaceMenuAction},
    sidebar::{
        hosted::project_groups::Groups,
        layout_tests::{CHILD_CWD, fixture_window, full_draw, snapshot},
    },
};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use std::sync::Arc;
use uuid::Uuid;

fn window(cx: &mut TestAppContext) -> (Entity<SheprdWindow>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(Groups::default()));
    let (view, cx) = cx.add_window_view(|window, cx| {
        crate::bind_keys(cx);
        let mut view = fixture_window(window, cx);
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
        let mut shell = snapshot(6);
        // Groups hold folders on this computer: a Windows one needs a drive.
        if cfg!(windows) {
            shell.workspaces[4].new_workspace_cwd = format!("C:{CHILD_CWD}");
        }
        view.live.snapshot = Some(Arc::new(shell));
        view.live.status = crate::state::ConnectionStatus::Connected;
        view.endpoints[0].live = view.live.clone();
        view
    });
    cx.simulate_resize(size(px(900.), px(700.)));
    (view, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
}

fn group_of(cx: &mut VisualTestContext, view: &Entity<SheprdWindow>, id: &str) -> Option<Uuid> {
    let workspace = view.read_with(cx, |view, cx| {
        let sessions = view.sidebar_sessions(view.selected_endpoint, cx);
        let merged = sessions.merged();
        merged.workspaces.iter().find(|w| w.id == id).cloned()
    });
    cx.update(|_, cx| cx.global::<Groups>().member(&workspace?).map(|(id, _)| id))
}

#[gpui::test]
fn a_typed_name_makes_a_group_and_lists_the_worktree_under_it(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |view, window, cx| {
        view.open_workspace_menu("w4", point(px(40.), px(40.)), window, cx);
    });
    let offered = view.read_with(cx, |view, _| {
        view.workspace_items()
            .iter()
            .any(|(action, _)| *action == WorkspaceMenuAction::MoveToGroup)
    });
    assert!(offered, "a local linked worktree can join a group");
    view.update_in(cx, |view, window, cx| {
        view.open_space_group_picker(window, cx)
    });
    draw(cx);
    assert!(cx.debug_bounds("space-group-picker").is_some());
    cx.simulate_input("This week");
    cx.simulate_keystrokes("enter");
    let week = group_of(cx, &view, "w4");
    assert!(week.is_some(), "moved into the new group");
    assert!(view.read_with(cx, |view, _| view.menu.page.is_none()));
    assert_eq!(
        group_of(cx, &view, "w3"),
        None,
        "its main checkout stays put"
    );
    draw(cx);
    let heading = format!("group-heading-{}", week.unwrap_or_default());
    assert!(cx.debug_bounds(heading.leak()).is_some());
    assert!(cx.debug_bounds("group-heading-rest").is_some());
}

#[gpui::test]
fn a_heading_menu_colors_renames_and_ungroups(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let id = cx.update(|_, cx| {
        let groups = cx.global_mut::<Groups>();
        groups.create_with("Parked", None, None).ok()
    });
    let Some(id) = id else {
        panic!("group made");
    };
    view.update_in(cx, |view, window, cx| {
        view.open_space_group_menu(id, point(px(40.), px(40.)), window, cx);
    });
    draw(cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.menu.page),
        Some(Page::SpaceGroupMenu)
    );
    let red = cx.debug_bounds("space-group-hue-1").map(|b| b.center());
    cx.simulate_click(red.unwrap_or_default(), Modifiers::default());
    let hue = cx.update(|_, cx| cx.global::<Groups>().get(id).and_then(|g| g.hue));
    assert_eq!(hue, Some(1));
    cx.simulate_input("Later");
    cx.simulate_keystrokes("enter");
    let name = cx.update(|_, cx| cx.global::<Groups>().get(id).map(|g| g.name.clone()));
    assert_eq!(name.as_deref(), Some("Later"));
    view.update_in(cx, |view, window, cx| {
        view.open_space_group_menu(id, point(px(40.), px(40.)), window, cx);
    });
    draw(cx);
    let ungroup = cx.debug_bounds("space-group-ungroup").map(|b| b.center());
    cx.simulate_click(ungroup.unwrap_or_default(), Modifiers::default());
    assert!(cx.update(|_, cx| cx.global::<Groups>().get(id).is_none()));
}

#[gpui::test]
fn a_group_change_from_outside_redraws_the_window(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    draw(cx);
    let redraws = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = redraws.clone();
    let _watch = cx.update(|_, cx| cx.observe(&view, move |_, _| counted.set(counted.get() + 1)));
    cx.update(|_, cx| {
        let groups = cx.global_mut::<Groups>();
        let _ = groups.create_with("Scripted", None, None);
    });
    cx.run_until_parked();
    assert!(
        redraws.get() > 0,
        "a script's group change reaches the sidebar"
    );
}
