use super::*;

#[gpui::test]
fn delete_and_force_warn_about_another_keeper_until_the_space_closes(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    for (shared, force) in [(true, false), (true, true), (false, true)] {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                if !force {
                    view.live.status = crate::state::ConnectionStatus::Connected;
                    view.open_workspace_menu("w4", Default::default(), window, cx);
                    view.open_workspace_dialog(WorkspaceAction::DeleteWorktree, window, cx);
                }
                let mut peer =
                    crate::session_model::of_snapshot(&sidebar::layout_tests::snapshot(6))
                        .workspaces
                        .remove(4);
                peer.id = "foo".into();
                peer.keeper = sheprd_session::Keeper::App;
                let path = peer.cwd.clone();
                view.set_core_session_for_test(sheprd_session::Session {
                    workspaces: shared.then_some(peer).into_iter().collect(),
                    ..Default::default()
                });
                view.menu.error = None;
                view.menu.deletion = Some(Deletion {
                    path: Some(path),
                    archive: ArchiveCheck::Read(None),
                    ..Deletion::new(None, force)
                });
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("dialog-shared-worktree").is_some(), shared);
        assert!(cx.debug_bounds("dialog-path").is_some());
    }
}
