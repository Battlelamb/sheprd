//! Window shortcuts while a herdr-core pane holds the keyboard and after it closes.

use super::commands::{id, window_with_split};
use crate::{
    SheprdWindow, actions::RunCommand, browser::Store, controls::Command,
    sidebar::layout_tests::full_draw,
};
use gpui::{Entity, KeyBinding, TestAppContext, VisualTestContext};

fn single_tab_workspace(
    cx: &mut TestAppContext,
) -> (Entity<SheprdWindow>, &mut VisualTestContext, String) {
    let (view, cx, tab) = window_with_split(cx, &["t1"]);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    let workspace = cx.update(|window, cx| {
        let workspace = view.update(cx, |view, cx| {
            let scope = crate::browser::scope(&view.endpoints[0]);
            let workspace = Store::update(cx, |store| {
                let workspace = store.keep_workspace(&scope, "project", "", false).unwrap();
                assert!(store.move_to_workspace(tab, &workspace));
                workspace
            });
            view.refresh_core_session(cx);
            assert!(view.focus_kept_workspace(&workspace, cx));
            view.show_core_pane(tab, &id("t1"), window, cx);
            workspace
        });
        full_draw(window, cx).clear(cx);
        assert!(view.read(cx).core_terminals.focused(window, cx));
        workspace
    });
    (view, cx, workspace)
}

#[gpui::test]
fn a_shell_exiting_in_the_last_tab_leaves_sidebar_search_focused(cx: &mut TestAppContext) {
    let (view, cx, _) = single_tab_workspace(cx);
    cx.update(|window, cx| {
        let search = view.read(cx).sidebar_search.focus(cx);
        window.focus(&search, cx);
        full_draw(window, cx).clear(cx);
        view.update(cx, |view, cx| {
            assert!(view.chrome_region.is_none());
            let tab = view.browser_tab_ids(cx)[0];
            view.close_browser_tab(tab, window, cx);
            assert!(view.open_workspace_tabs(cx).is_empty());
        });
        full_draw(window, cx).clear(cx);
        assert!(search.is_focused(window));
    });
}

#[gpui::test]
fn close_workspace_shortcut_works_after_the_last_tab_closes(cx: &mut TestAppContext) {
    let (view, cx, workspace) = single_tab_workspace(cx);
    cx.update(|window, cx| {
        cx.bind_keys([KeyBinding::new(
            "cmd-shift-w",
            RunCommand {
                command: Command::CloseWorkspace,
            },
            None,
        )]);
        view.update(cx, |view, cx| {
            view.config.confirm_close_workspace = false;
            view.command(Command::CloseTab, window, cx);
        });
        full_draw(window, cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(view.kept_in_front(), Some(workspace.as_str()));
        assert!(view.open_workspace_tabs(cx).is_empty());
    });
    cx.simulate_keystrokes("cmd-shift-w");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.update_workspace_dialog(window, cx);
            assert!(!view.is_kept_workspace(&workspace));
        });
    });
}

/// A window command that sends Herdr 1 nothing used to end by focusing the
/// window's own handle, which nothing draws over a Herdr 2 tab: the keyboard
/// then sat on no drawn element and every shortcut and menu command read as
/// unavailable.
#[gpui::test]
fn window_commands_keep_a_focused_core_pane_and_stay_available(cx: &mut TestAppContext) {
    let (view, cx, tab) = window_with_split(cx, &["t1"]);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            // Past the handshake, so a command runs to its end.
            let selected = view.selected_endpoint;
            view.endpoints[selected].request_surface_for_test();
            view.show_core_pane(tab, &id("t1"), window, cx);
        });
        full_draw(window, cx).clear(cx);
    });
    let commands = [
        Command::ToggleSidebar,
        Command::ToggleSidebar,
        Command::ToggleStatusBar,
        Command::ToggleStatusBar,
    ];
    for command in commands {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.command(command, window, cx));
            full_draw(window, cx).clear(cx);
            assert!(
                view.read(cx).core_terminals.focused(window, cx),
                "{command:?} took the keyboard from the Herdr 2 pane"
            );
            for available in [Command::ToggleSidebar, Command::Tab] {
                assert!(
                    window.is_action_available(&RunCommand { command: available }, cx),
                    "{available:?} unavailable after {command:?}"
                );
            }
        });
    }
}
