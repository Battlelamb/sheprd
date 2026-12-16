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
