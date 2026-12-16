use super::*;
use crate::sidebar::workspaces::visible_workspace_rows;
use sheprd_session::Keeper;

#[test]
fn shared_linked_rows_stay_together_with_or_without_the_main_checkout() {
    let mut spaces = crate::session_model::of_snapshot(&layout_tests::snapshot(6)).workspaces;
    let mut peer = spaces[4].clone();
    peer.keeper = Keeper::App;
    peer.id = "foo".into();
    spaces.push(peer);
    let rows = |spaces: &[sheprd_session::Workspace],
                collapsed: &std::collections::HashSet<String>| {
        visible_workspace_rows(spaces, collapsed, &Default::default())
            .into_iter()
            .map(|(i, depth, _)| (i, depth))
            .collect::<Vec<_>>()
    };
    let open = Default::default();
    assert_eq!(&rows(&spaces, &open)[3..], [(3, 0), (4, 1), (6, 2), (5, 1)]);
    let folded = [layout_tests::REPO_KEY.to_owned()].into();
    assert_eq!(&rows(&spaces, &folded)[3..], [(3, 0)]);
    spaces[3].worktree = None;
    assert_eq!(&rows(&spaces, &open)[3..], [(3, 0), (4, 0), (6, 1), (5, 0)]);
}

#[test]
fn older_fold_does_not_separate_spaces_on_one_worktree() {
    let spaces = crate::session_model::of_snapshot(&layout_tests::snapshot(6)).workspaces;
    let entries = vec![
        (3, 0, Some(layout_tests::REPO_KEY.into())),
        (4, 1, None),
        (5, 2, None),
    ];
    let folded =
        crate::sidebar::older::fold(entries.clone(), &spaces, |_| true, &Default::default());
    assert_eq!(folded.entries, entries);
}
