use super::*;
use crate::controls::Command;

/// A closed (dotted) project row stays listed, but previous and next workspace
/// never land on it, as landing reopens the folder as a new space. Its number
/// still opens it.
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
        let is_closed = |(host, id): &(usize, String)| {
            view.is_closed_project_row(&view.endpoints[*host].id, id, cx)
        };
        let at = listed.iter().position(is_closed).unwrap();
        let live: Vec<_> = listed
            .iter()
            .filter(|row| !is_closed(row))
            .cloned()
            .collect();
        let front = view.browser_key().map(|(_, id)| id);
        let current = live
            .iter()
            .position(|(host, id)| *host == view.selected_endpoint && Some(id) == front.as_ref());
        let last = live.len() - 1;

        // Next and previous pass over the closed row.
        let next = current.map_or(0, |index| (index + 1) % live.len());
        let previous = current.map_or(last, |index| (index + last) % live.len());
        assert_eq!(
            view.workspace_step(Command::NextWorkspace, cx).as_ref(),
            live.get(next)
        );
        assert_eq!(
            view.workspace_step(Command::PreviousWorkspace, cx).as_ref(),
            live.get(previous)
        );

        // A number still means the row the compact rail shows it on.
        let host = listed[at].0;
        assert_eq!(host, view.selected_endpoint);
        let number = listed[..=at].iter().filter(|row| row.0 == host).count();
        let number = Command::WorkspaceNumber(u8::try_from(number).unwrap());
        assert_eq!(view.workspace_step(number, cx).as_ref(), listed.get(at));
    });
}
