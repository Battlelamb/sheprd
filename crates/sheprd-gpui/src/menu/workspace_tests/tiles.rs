use super::*;
use crate::menu::workspace::popover::{Label, Tile, layout};

fn tile(action: WorkspaceMenuAction, label: Label, enabled: bool) -> Tile {
    Tile {
        action,
        label,
        enabled,
    }
}

#[test]
fn every_slot_keeps_its_place_and_grays_what_is_unavailable() {
    use WorkspaceMenuAction::*;
    // A plain checkout: no worktree, fan-out, or teleport to offer.
    let items = [
        (Dialog(WorkspaceAction::Rename), Label::RENAME),
        (Dialog(WorkspaceAction::Close), Label::CLOSE),
    ];
    let (tiles, rest) = layout(&items);
    assert_eq!(
        tiles,
        [
            tile(
                Dialog(WorkspaceAction::NewWorktree),
                Label::NEW_WORKTREE,
                false
            ),
            tile(Dialog(WorkspaceAction::Rename), Label::RENAME, true),
            tile(Dialog(WorkspaceAction::Close), Label::CLOSE, true),
            tile(
                Dialog(WorkspaceAction::DeleteWorktree),
                Label::DELETE_WORKTREE,
                false
            ),
        ]
    );
    assert!(rest.is_empty());
}

#[test]
fn delete_is_last_and_group_close_preserves_its_scope() {
    use WorkspaceMenuAction::*;
    let items = [
        (Dialog(WorkspaceAction::NewWorktree), Label::NEW_WORKTREE),
        (Dialog(WorkspaceAction::Rename), Label::RENAME),
        (Teleport, Label::TELEPORT),
        (TeleportBack, Label::TELEPORT_BACK),
        (Dialog(WorkspaceAction::Close), Label::CLOSE_GROUP),
        (Dialog(WorkspaceAction::OpenWorktree), Label::OPEN_WORKTREE),
        (Collapse, Label::COLLAPSE_GROUP),
        (
            Dialog(WorkspaceAction::DeleteWorktree),
            Label::DELETE_WORKTREE,
        ),
    ];
    let (tiles, rest) = layout(&items);
    assert!(tiles.iter().all(|tile| tile.enabled));
    assert_eq!(tiles[0].action, Dialog(WorkspaceAction::NewWorktree));
    assert_eq!(tiles[1].action, Dialog(WorkspaceAction::Rename));
    assert_eq!(tiles[2].label, Label::CLOSE_GROUP);
    assert_eq!(tiles[3].action, Dialog(WorkspaceAction::DeleteWorktree));
    assert_eq!(
        rest,
        [
            (Teleport, Label::TELEPORT),
            (TeleportBack, Label::TELEPORT_BACK),
            (Dialog(WorkspaceAction::OpenWorktree), Label::OPEN_WORKTREE),
            (Collapse, Label::COLLAPSE_GROUP),
        ]
    );
}

#[test]
fn fan_out_and_teleport_variants_are_secondary_rows() {
    use WorkspaceMenuAction::*;
    let items = [
        (Dialog(WorkspaceAction::Rename), Label::RENAME),
        (FanOut, Label::FAN_OUT_COMPARISON),
        (GoToTeleported, Label::GO_TO_TELEPORTED),
        (ClearTeleported, Label::CLEAR_TELEPORTED),
        (Dialog(WorkspaceAction::Close), Label::CLOSE),
    ];
    let (_, rest) = layout(&items);
    assert_eq!(rest, items[1..4]);
}

#[gpui::test]
fn the_keyboard_walks_actions_in_the_order_they_are_drawn(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.status = crate::state::ConnectionStatus::Connected;
            view.open_workspace_menu("w3", Default::default(), window, cx);
        })
    });
    let items = cx.update(|_, cx| view.read(cx).workspace_items());
    let (tiles, rest) = layout(&items);
    // The header's toggle, then the grid and the rows under it.
    let mut drawn: Vec<_> = items
        .iter()
        .copied()
        .filter(|(action, _)| action.in_header())
        .chain(
            tiles
                .iter()
                .filter(|tile| tile.enabled)
                .map(|tile| (tile.action, tile.label)),
        )
        .chain(rest)
        .map(|item| item.0)
        .collect();
    drawn.insert(1, WorkspaceMenuAction::CopyBranch);
    let items = cx.update(|_, cx| view.read(cx).workspace_menu_actions());
    assert_eq!(drawn, items);
    // Right walks forward and left walks back, like down and up.
    for (key, expected) in [
        ("right", 0),
        ("right", 1),
        ("left", 0),
        ("left", items.len() - 1),
    ] {
        cx.simulate_keystrokes(key);
        cx.update(|_, cx| {
            assert_eq!(
                view.read(cx).menu.workspace_selected,
                Some(items[expected]),
                "{key}"
            );
        });
    }
}

#[gpui::test]
fn one_shortcut_row_above_aligned_secondary_actions(cx: &mut gpui::TestAppContext) {
    use gpui::{Bounds, Pixels, px};
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    // One icon column and one label column, across popovers opened at the same anchor.
    let mut measure =
        |id: &str, labels: &[&'static str]| -> Vec<(Bounds<Pixels>, Bounds<Pixels>)> {
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.live.status = crate::state::ConnectionStatus::Connected;
                    view.dismiss_menu(window, cx);
                    view.open_workspace_menu(id, Default::default(), window, cx);
                });
                window.draw(cx).clear(cx);
            });
            labels
                .iter()
                .map(|label| {
                    let icon = cx
                        .debug_bounds(format!("workspace-menu-icon-{label}").leak())
                        .unwrap();
                    let text = cx
                        .debug_bounds(format!("workspace-menu-label-{label}").leak())
                        .unwrap();
                    (icon, text)
                })
                .collect()
        };
    let measured = measure("w3", &["Open worktree...", "Collapse group"]);
    let shortcuts = measure(
        "w4",
        &[
            "New worktree",
            "Rename",
            "Close",
            "Delete worktree checkout",
        ],
    );
    for pair in shortcuts.windows(2) {
        assert!(pair[0].0.right() < pair[1].0.left());
        assert_eq!(pair[0].0.top(), pair[1].0.top());
        assert_eq!(pair[0].1.top(), pair[1].1.top());
    }
    let (icon, text) = measured[0];
    for (other_icon, other_text) in &measured[1..] {
        assert!((other_icon.center().x - icon.center().x).abs() <= px(0.5));
        assert_eq!(other_text.left(), text.left());
        assert!((other_icon.center().y - other_text.center().y).abs() <= px(1.));
    }
    assert!(icon.right() <= text.left());
}

#[gpui::test]
fn branch_copy_and_delete_target_the_linked_checkout(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.status = crate::state::ConnectionStatus::Connected;
            view.open_workspace_menu("w4", Default::default(), window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes("down down enter");
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).menu.workspace_selected,
            Some(WorkspaceMenuAction::CopyBranch)
        );
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("worktree/sidebar-child")
        );
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    });
    let branch = cx.debug_bounds("workspace-menu-branch").unwrap();
    cx.simulate_click(branch.center(), Default::default());
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref(),
            Some("worktree/sidebar-child")
        );
        assert_eq!(view.read(cx).menu.page, Some(crate::menu::Page::Workspace));
    });
    let delete = cx
        .debug_bounds("workspace-menu-Delete worktree checkout")
        .unwrap();
    cx.simulate_click(delete.center(), Default::default());
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.menu.page,
            Some(crate::menu::Page::Dialog(WorkspaceAction::DeleteWorktree))
        );
        assert_eq!(target_id(view), Some("w4"));
    });
}
