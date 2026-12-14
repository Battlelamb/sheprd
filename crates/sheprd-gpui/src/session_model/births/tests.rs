use super::*;
use sheprd_session::{Keeper, Worktree};
use std::time::Duration;

fn workspace(id: &str, keeper: Keeper, linked: bool) -> Workspace {
    Workspace {
        ahead_behind: None,
        branch: None,
        cwd: format!("/repo/{id}"),
        custom_label: false,
        id: id.to_owned(),
        keeper,
        label: id.to_owned(),
        status: sheprd_client::protocol::AgentStatus::Unknown,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: Some(Worktree {
            key: "/repo/.git".to_owned(),
            label: "repo".to_owned(),
            linked,
        }),
    }
}

fn births(times: &[(&str, u64)]) -> Births {
    Births::new(
        times
            .iter()
            .map(|&(id, secs)| {
                let at = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
                (format!("/repo/{id}"), at)
            })
            .collect(),
    )
}

fn ids(workspaces: &[Workspace]) -> Vec<&str> {
    workspaces.iter().map(|w| w.id.as_str()).collect()
}

#[test]
fn a_herdr_1_worktree_made_after_a_kept_one_lists_after_it() {
    let mut workspaces = vec![
        workspace("main", Keeper::Herdr1, false),
        workspace("old", Keeper::Herdr1, true),
        workspace("newest", Keeper::Herdr1, true),
        workspace("kept", Keeper::App, true),
    ];
    births(&[("old", 1), ("newest", 30), ("kept", 20)])
        .interleave(&mut workspaces, &Order::default());
    assert_eq!(ids(&workspaces), ["main", "old", "kept", "newest"]);
}

#[test]
fn each_keepers_own_order_stands() {
    // The user moved `b` above `a` in Herdr 1, though `a` is older.
    let mut workspaces = vec![
        workspace("b", Keeper::Herdr1, true),
        workspace("a", Keeper::Herdr1, true),
        workspace("kept", Keeper::App, true),
    ];
    births(&[("a", 10), ("b", 30), ("kept", 20)]).interleave(&mut workspaces, &Order::default());
    assert_eq!(
        ids(&workspaces),
        ["kept", "b", "a"],
        "kept is older than b, which stays above a"
    );
}

#[test]
fn unknown_times_keep_herdr_1_first() {
    let mut workspaces = vec![
        workspace("a", Keeper::Herdr1, true),
        workspace("kept", Keeper::App, true),
    ];
    births(&[("kept", 1)]).interleave(&mut workspaces, &Order::default());
    assert_eq!(ids(&workspaces), ["a", "kept"]);
    Births::default().interleave(&mut workspaces, &Order::default());
    assert_eq!(ids(&workspaces), ["a", "kept"]);
}

#[test]
fn other_rows_keep_their_places() {
    let mut other = workspace("elsewhere", Keeper::Herdr1, true);
    other.worktree.as_mut().unwrap().key = "/other/.git".to_owned();
    let mut workspaces = vec![
        workspace("main", Keeper::Herdr1, false),
        workspace("a", Keeper::Herdr1, true),
        other,
        workspace("kept-main", Keeper::App, false),
        workspace("kept", Keeper::App, true),
    ];
    births(&[("a", 20), ("kept", 10), ("elsewhere", 1)])
        .interleave(&mut workspaces, &Order::default());
    assert_eq!(
        ids(&workspaces),
        ["main", "kept", "elsewhere", "kept-main", "a"]
    );
}

#[test]
fn worktrees_the_user_placed_keep_that_order() {
    let mut workspaces = vec![
        workspace("a", Keeper::Herdr1, true),
        workspace("kept", Keeper::App, true),
    ];
    let order = Order::new(["kept", "a"]);
    births(&[("a", 1), ("kept", 20)]).interleave(&mut workspaces, &order);
    assert_eq!(
        ids(&workspaces),
        ["kept", "a"],
        "placed above, though newer"
    );
}
