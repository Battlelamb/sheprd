use super::*;
use crate::menu::workspace::popover::Label;
use crate::worktree_notes::Notes;

/// The menu offers the toggle that undoes the checkout's protection, and the
/// toggle applies it at once, so merged cleanup then leaves the checkout out.
#[gpui::test]
fn the_menu_protects_a_checkout_from_cleanup(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = sidebar::layout_tests::fixture_window(window, cx);
        view.live.status = crate::state::ConnectionStatus::Connected;
        view
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let workspace = view.live.snapshot.as_ref().unwrap().workspaces[4].clone();
            let (id, key, branch) = (
                workspace.workspace_id.clone(),
                workspace.worktree.unwrap().key,
                workspace.branch.unwrap(),
            );
            let endpoint = view.endpoints[view.selected_endpoint].id.clone();
            let protected = |cx: &gpui::App| {
                Notes::of(cx).is_some_and(|n| n.is_protected(&endpoint, &key, &branch))
            };
            let offers = |view: &SheprdWindow, wanted: (WorkspaceMenuAction, Label)| {
                view.workspace_items().contains(&wanted)
            };

            view.open_workspace_menu(&id, Default::default(), window, cx);
            assert!(offers(
                view,
                (WorkspaceMenuAction::Protect(true), Label::PROTECT)
            ));
            view.activate_workspace_menu(WorkspaceMenuAction::Protect(true), window, cx);
            assert!(view.menu.page.is_none());
            assert!(protected(cx));
            assert!(view.flash.is_some(), "the toggle says what changed");

            view.open_workspace_menu(&id, Default::default(), window, cx);
            assert!(offers(
                view,
                (WorkspaceMenuAction::Protect(false), Label::ALLOW_CLEANUP)
            ));
            view.activate_workspace_menu(WorkspaceMenuAction::Protect(false), window, cx);
            assert!(!protected(cx));
        })
    });
}

/// A workspace that is no Git checkout on a branch has nothing to protect.
#[gpui::test]
fn no_toggle_without_a_branch(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let plain = view
                .live
                .snapshot
                .as_ref()
                .unwrap()
                .workspaces
                .iter()
                .find(|workspace| workspace.worktree.is_none() || workspace.branch.is_none())
                .map(|workspace| workspace.workspace_id.clone())
                .unwrap();
            view.open_workspace_menu(&plain, Default::default(), window, cx);
            assert!(
                !view
                    .workspace_items()
                    .iter()
                    .any(|(action, _)| matches!(action, WorkspaceMenuAction::Protect(_)))
            );
        })
    });
}

/// Protecting from a menu opened before the CLI or another window protected
/// the checkout succeeds quietly rather than reporting a refusal.
#[gpui::test]
fn protecting_an_already_protected_checkout_is_no_error(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = sidebar::layout_tests::fixture_window(window, cx);
        view.live.status = crate::state::ConnectionStatus::Connected;
        view
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let workspace = view.live.snapshot.as_ref().unwrap().workspaces[4].clone();
            let branch = workspace.branch.clone().unwrap();
            let checkout = crate::worktree_notes::Checkout {
                endpoint: view.endpoints[view.selected_endpoint].id.clone(),
                repo_key: workspace.worktree.unwrap().key,
                branch: branch.clone(),
            };
            view.open_workspace_menu(&workspace.workspace_id, Default::default(), window, cx);
            assert!(
                view.workspace_items()
                    .contains(&(WorkspaceMenuAction::Protect(true), Label::PROTECT))
            );
            Notes::update(cx, |notes| notes.set_protected(checkout, true));
            view.activate_workspace_menu(WorkspaceMenuAction::Protect(true), window, cx);
            assert_eq!(
                view.flash.as_ref().map(|(flash, _)| flash),
                Some(&crate::window::Flash::success(crate::i18n::fl!(
                    "worktree-popover-protected",
                    branch = branch
                ))),
                "the checkout is protected, as asked"
            );
        })
    });
}
