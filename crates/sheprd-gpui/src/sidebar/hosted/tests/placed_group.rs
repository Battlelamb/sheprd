use super::*;
use crate::sidebar::{
    hosted::project_groups::Groups,
    layout_tests::{CHILD_CWD, LONG_BRANCH_CWD, fixture_window, snapshot},
};

/// Moonframe lists a linked worktree in the group it was placed in on its
/// own, as the native sidebar does, and its project in the project's group.
#[gpui::test]
fn a_worktree_placed_on_its_own_lists_in_its_group(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Groups::default()));
    let (view, cx) = cx.add_window_view(fixture_window);
    let state = view.update(cx, |view, cx| {
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
        let mut shell = snapshot(6);
        // Groups hold folders on this computer: a Windows one needs a drive.
        if cfg!(windows) {
            shell.workspaces[4].new_workspace_cwd = format!("C:{CHILD_CWD}");
            shell.workspaces[5].new_workspace_cwd = format!("C:{LONG_BRANCH_CWD}");
        }
        view.live.snapshot = Some(Arc::new(shell));
        let sessions = view.sidebar_sessions(view.selected_endpoint, cx);
        let merged = sessions.merged();
        let find = |id: &str| merged.workspaces.iter().find(|w| w.id == id).cloned();
        let (main, linked) = (find("w3").unwrap(), find("w4").unwrap());
        let groups = cx.global_mut::<Groups>();
        let parked = groups.create_with("Parked", None, None).unwrap();
        let week = groups.create_with("This week", None, None).unwrap();
        groups.place(&main, Some(parked));
        groups.place(&linked, Some(week));
        (view.hosted_state(cx), parked, week)
    });
    let (state, parked, week) = state;
    let rows = state.main["workspaces"].as_array().unwrap();
    let group = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == id)
            .map(|row| row["project_group"].clone())
    };
    assert_eq!(group("w3"), Some(Value::String(parked.to_string())));
    assert_eq!(group("w4"), Some(Value::String(week.to_string())));
    assert_eq!(group("w5"), Some(Value::String(parked.to_string())));
}
