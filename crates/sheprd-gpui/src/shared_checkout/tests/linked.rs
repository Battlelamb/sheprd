use super::*;
use crate::session_model::Sessions;

fn linked(name: &str, path: &str) -> Workspace {
    let mut space = workspace(name, path, Some(KEY), true, AgentStatus::Idle);
    space.custom_label = true;
    space
}

#[test]
fn linked_spaces_name_each_other_across_keepers_and_keep_contention() {
    let mut h1 = session(vec![linked("foo", "/trees/a"), linked("other", "/trees/b")]);
    let mut core = session(vec![linked("fine-valley", "/trees/a/")]);
    core.workspaces[0].keeper = Keeper::App;
    let sharing = HostSharing::of_sessions([&h1, &core]);
    assert_eq!(
        marks(&sharing, 0, 2),
        [Some((Sharing::Quiet, "fine-valley")), None]
    );
    assert_eq!(marks(&sharing, 1, 1), [Some((Sharing::Quiet, "foo"))]);

    h1.agents.push(agent("foo", AgentStatus::Working));
    core.agents.push(agent("fine-valley", AgentStatus::Working));
    let sharing = HostSharing::of_sessions([&h1, &core]);
    assert_eq!(
        marks(&sharing, 0, 2),
        [Some((Sharing::Contended, "fine-valley")), None]
    );
    assert_eq!(marks(&sharing, 1, 1), [Some((Sharing::Contended, "foo"))]);
}

#[test]
fn missing_paths_and_matching_branches_do_not_link_different_checkouts() {
    let other = workspace(
        "clone",
        "/trees/a",
        Some("/other/.git"),
        true,
        AgentStatus::Idle,
    );
    let spaces = session(vec![
        linked("a", "/trees/a"),
        linked("b", "/trees/b"),
        other,
        linked("missing", ""),
        linked("missing2", ""),
    ]);
    assert_eq!(marks(&HostSharing::of_sessions([&spaces]), 0, 5), [None; 5]);
}

#[test]
fn removal_uses_the_verified_path_and_excludes_only_the_target_keeper_and_id() {
    let mut peer = linked("same-id", r"c:\trees\A\src");
    peer.keeper = Keeper::App;
    peer.worktree = None;
    let sessions = Sessions {
        herdr_1: Some(
            session(vec![
                linked("same-id", "C:/trees/a"),
                linked("other", "C:/trees/ab"),
            ])
            .into(),
        ),
        core: Some(session(vec![peer]).into()),
        ..Default::default()
    };
    let others: Vec<_> = other_spaces(&sessions, Keeper::Herdr1, "same-id", "C:/trees/a/")
        .map(|w| w.keeper)
        .collect();
    assert_eq!(others, [Keeper::App]);
    assert_eq!(
        other_spaces(&sessions, Keeper::Herdr1, "same-id", "").count(),
        0
    );
}
