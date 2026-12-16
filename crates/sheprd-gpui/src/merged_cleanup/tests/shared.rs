use super::*;

#[gpui::test]
fn an_idle_peer_prevents_unattended_deletion(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    view.update(cx, |view, cx| {
        let candidate = window::merged_window(view);
        let mut peer = kept::kept("another", true, sheprd_session::Keeper::App);
        peer.cwd = view.live.snapshot.as_ref().unwrap().workspaces[4]
            .new_workspace_cwd
            .clone();
        view.set_core_session_for_test(sheprd_session::Session {
            workspaces: vec![peer],
            ..Default::default()
        });
        assert_eq!(
            view.merged_decision(&candidate, &clean(), AgentStatus::Idle, false, cx),
            Err(Skip::SharedCheckout)
        );
        assert_eq!(
            view.merged_decision(&candidate, &clean(), AgentStatus::Idle, true, cx),
            Ok(Action::Ask)
        );
    });
}

#[gpui::test]
fn cleanup_of_a_subfolder_protects_root_and_sibling_spaces(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    view.update(cx, |view, cx| {
        let mut candidate = window::merged_window(view);
        let report = clean();
        let mut target = kept::kept("target", true, sheprd_session::Keeper::App);
        target.cwd = format!("{}/src", report.checkout);
        target.branch = Some(candidate.input.branch.clone());
        target.worktree.as_mut().unwrap().key = candidate.input.repo_key.clone().unwrap();
        candidate.workspace = target.id.clone();
        candidate.input.checkout = Some(target.cwd.clone());
        view.set_core_session_for_test(sheprd_session::Session {
            workspaces: vec![target],
            ..Default::default()
        });
        for suffix in ["", "/docs", "-other"] {
            Arc::make_mut(view.live.snapshot.as_mut().unwrap()).workspaces[4].new_workspace_cwd =
                format!("{}{suffix}", report.checkout);
            let result = view.merged_decision(&candidate, &report, AgentStatus::Idle, false, cx);
            assert_eq!(
                result,
                if suffix == "-other" {
                    Ok(Action::Remove)
                } else {
                    Err(Skip::SharedCheckout)
                }
            );
        }
    });
}
