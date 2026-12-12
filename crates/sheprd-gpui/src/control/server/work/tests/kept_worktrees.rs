use super::*;
use crate::{browser::Location, core_terminals::panes::Panes};
use sheprd_backend::TerminalId;

#[gpui::test]
fn scripts_and_listing_accept_an_app_kept_checkout_without_herdr(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            let folder = if cfg!(windows) {
                "C:/src/tools"
            } else {
                "/src/tools"
            };
            view.core_terminals.seed_checkout_for_test(
                folder,
                Some(sheprd_vcs::git::Identity {
                    branch: Some("feature".into()),
                    key: format!("{folder}/.git"),
                    label: "tools".into(),
                    linked: true,
                    root: String::new(),
                }),
            );
            let terminal = TerminalId::new("t1").unwrap();
            let location = Location::core_terminal(Panes::single(terminal.clone()), false);
            let id = view
                .open_kept_workspace(None, std::path::Path::new(folder), location, window, cx)
                .unwrap();
            let tab = view.core_terminals.tab_of(&terminal).unwrap();
            let scope = crate::browser::scope(&view.endpoints[0]);
            view.core_terminals.place_for_test(tab, scope, &id);
            let caller = Caller {
                terminal_id: Some("t1".into()),
                ..caller(None)
            };
            let response = worktrees::list(view, &caller);
            let Response::Work {
                reply: crate::control::protocol::work::Reply::Worktrees { worktrees },
            } = response
            else {
                panic!("kept listing")
            };
            assert!(
                worktrees
                    .iter()
                    .any(|tree| tree.workspace == id && tree.path == folder && tree.linked)
            );
            let response = flows::script(
                view,
                &caller,
                crate::control::protocol::work::Script::Run,
                cx,
            );
            assert!(matches!(response, Response::Done { .. }), "{response:?}");
            assert!(view.worktree_script.is_some());
        })
    });
}

#[gpui::test]
fn a_worktree_dialog_refuses_a_herdr_workspace_instead_of_routing_elsewhere(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            connected(view);
            let response = worktrees::dialog(
                view,
                &caller(Some("w3")),
                worktrees::Dialog::Delete,
                window,
                cx,
            );
            assert_eq!(error_code(&response), Some(ErrorCode::Unsupported));
            assert!(view.menu.page.is_none());
        })
    });
}

/// Any workspace can ask for a new worktree on any backend: a Herdr 1
/// workspace's dialog opens for a creation, while opening and deleting stay
/// with Herdr's own command.
#[gpui::test]
fn a_herdr_workspace_may_create_a_worktree(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            connected(view);
            let create = worktrees::Dialog::Create(worktrees::Create {
                branch: Some("feat/any".into()),
                backend: Some(sheprd_backend::WorktreeBackend::CORE),
                ..Default::default()
            });
            let response = worktrees::dialog(view, &caller(Some("w3")), create, window, cx);
            assert!(matches!(response, Response::Done { .. }), "{response:?}");
            assert_eq!(
                view.menu.page,
                Some(crate::menu::Page::Dialog(
                    crate::menu::WorkspaceAction::NewWorktree
                ))
            );
            view.dismiss_menu(window, cx);
            let open = worktrees::dialog(
                view,
                &caller(Some("w3")),
                worktrees::Dialog::Open,
                window,
                cx,
            );
            assert_eq!(error_code(&open), Some(ErrorCode::Unsupported));
        })
    });
}

/// `--cwd` branches the repository holding that folder, through the
/// workspace open in it, whatever the caller's own workspace is; a folder no
/// workspace is open in is refused with what to do.
#[gpui::test]
fn create_with_a_folder_branches_that_folders_repository(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            connected(view);
            let root = REPO_KEY.trim_end_matches("/.git");
            let create = |cwd: String| {
                worktrees::Dialog::Create(worktrees::Create {
                    cwd: Some(cwd),
                    ..Default::default()
                })
            };
            let response = worktrees::dialog(
                view,
                &caller(Some("w0")),
                create(format!("{root}/src")),
                window,
                cx,
            );
            assert!(matches!(response, Response::Done { .. }), "{response:?}");
            assert_eq!(
                view.menu.target_workspace(),
                Some("w3"),
                "the agent-launcher main checkout, not the caller's w0"
            );
            view.dismiss_menu(window, cx);
            let missing = worktrees::dialog(
                view,
                &caller(Some("w0")),
                create(format!("{root}-elsewhere")),
                window,
                cx,
            );
            assert_eq!(error_code(&missing), Some(ErrorCode::WorkspaceNotFound));
            let Response::Error { message, .. } = missing else {
                unreachable!()
            };
            assert!(message.contains("sheprd space create --cwd"), "{message}");
            assert!(view.menu.page.is_none());
        })
    });
}
