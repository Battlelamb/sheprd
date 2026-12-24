use super::*;

/// A closed (dotted) project row stays listed, but previous and next
/// workspace never land on it, as landing reopens the folder as a new space.
#[gpui::test]
fn workspace_steps_skip_closed_project_rows(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        let scope = crate::browser::scope(&view.read(cx).endpoints[0]);
        let workspace = sheprd_session::Workspace {
            ahead_behind: None,
            branch: None,
            cwd: std::env::temp_dir()
                .join("sheprd-step-closed")
                .to_string_lossy()
                .into_owned(),
            custom_label: true,
            id: "w_closed".into(),
            keeper: sheprd_session::Keeper::Herdr1,
            label: "closed".into(),
            status: AgentStatus::Idle,
            tabs: Vec::new(),
            tokens: Vec::new(),
            worktree: None,
        };
        crate::browser::Store::update(cx, |store| {
            store.remember_closed_project(&scope, "boot", &workspace, None);
        });
        let view = view.read(cx);
        let listed = view.sidebar_workspaces(cx);
        let closed = listed
            .iter()
            .filter(|(host, id)| view.is_closed_project_row(&view.endpoints[*host].id, id, cx))
            .count();
        assert_eq!(closed, 1, "the closed row is still listed");
        assert_eq!(view.stepping_workspaces(cx).len(), listed.len() - 1);
    });
}
