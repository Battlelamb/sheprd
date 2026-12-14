#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use sheprd_client::protocol::ClientShellSnapshot;
use sheprd_client::protocol::ClientShellWorktree;

mod wanted;
mod wsl_hosts;

const KEY: &str = "/repo/.git";

/// Two agents: p0 in w4 (a linked worktree on `feature`), p1 in w0 (no
/// worktree), both idle.
fn snapshot() -> ClientShellSnapshot {
    let mut snapshot: ClientShellSnapshot = serde_json::from_value(serde_json::json!({
        "boot_id": "checkpoint-test", "revision": 1,
        "update_install_command": "", "latest_release_notes_available": false,
        "integration_updates_available": false, "worktree_directory": "",
        "tab_bar_right": [], "tab_bar_right_separator": "", "agent_order": [],
        "tabs": [{
            "tab_id": "t0", "workspace_id": "w0", "number": 1, "label": "tab 1",
            "custom_label": false, "zoomed": false, "focused": true, "agent_status": "working"
        }],
        "panes": [], "commands": [],
        "workspaces": (0..5).map(|i| serde_json::json!({
            "workspace_id": format!("w{i}"), "active_tab_id": "t0", "new_workspace_cwd": "/tmp",
            "number": i + 1, "label": "workspace", "custom_label": false,
            "branch": if i == 0 { "main" } else { "other" }, "worktree": null,
            "tokens": [], "focused": i == 0, "agent_status": "working"
        })).collect::<Vec<_>>(),
        "agents": (0..2).map(|i| serde_json::json!({
            "pane_id": format!("p{i}"), "workspace_id": "w0", "tab_id": "t0",
            "name": "agent", "display_agent": if i == 0 { "Claude Code" } else { "agent" },
            "agent": "claude", "agent_status": "working", "state_change_seq": 0,
            "state_labels": [], "tokens": [], "focused": false
        })).collect::<Vec<_>>()
    }))
    .unwrap();
    snapshot.workspaces[4].worktree = Some(ClientShellWorktree {
        key: KEY.into(),
        label: "repo".into(),
        is_linked_worktree: true,
    });
    snapshot.workspaces[4].branch = Some("feature".into());
    snapshot.agents[0].workspace_id = "w4".into();
    snapshot.agents[1].workspace_id = "w0".into();
    for agent in &mut snapshot.agents {
        agent.agent_status = AgentStatus::Idle;
    }
    snapshot
}

fn with(statuses: [AgentStatus; 2]) -> Arc<ClientShellSnapshot> {
    let mut snapshot = snapshot();
    for (agent, status) in snapshot.agents.iter_mut().zip(statuses) {
        agent.agent_status = status;
    }
    Arc::new(snapshot)
}

/// What the app reads from a snapshot, for what checkpoints look at:
/// agents and the checkouts of their workspaces.
fn session(snapshot: &ClientShellSnapshot) -> Arc<Session> {
    use sheprd_session::{Agent, Keeper, Workspace, Worktree};
    Arc::new(Session {
        agents: snapshot
            .agents
            .iter()
            .map(|agent| Agent {
                focused: agent.focused,
                identity: agent.agent.clone(),
                name: agent.display_agent.clone().unwrap_or_default(),
                pane: agent.pane_id.clone(),
                status: agent.agent_status,
                tab: agent.tab_id.clone(),
                workspace: agent.workspace_id.clone(),
            })
            .collect(),
        focused: snapshot.focused_workspace_id.clone(),
        workspaces: snapshot
            .workspaces
            .iter()
            .map(|workspace| Workspace {
                ahead_behind: None,
                branch: workspace.branch.clone(),
                cwd: workspace.new_workspace_cwd.clone(),
                custom_label: workspace.custom_label,
                id: workspace.workspace_id.clone(),
                keeper: Keeper::Herdr1,
                label: workspace.label.clone(),
                status: workspace.agent_status,
                tabs: Vec::new(),
                tokens: Vec::new(),
                worktree: workspace.worktree.as_ref().map(|tree| Worktree {
                    key: tree.key.clone(),
                    label: tree.label.clone(),
                    linked: tree.is_linked_worktree,
                }),
            })
            .collect(),
    })
}

fn observe(
    checkpoints: &mut Checkpoints,
    endpoint: &str,
    host: &Host,
    snapshot: &Arc<ClientShellSnapshot>,
) {
    checkpoints.observe(endpoint, host, &snapshot.boot_id, &session(snapshot));
}

fn feature() -> Checkout {
    Checkout::new(Host::Local, KEY, Some("feature")).unwrap()
}

fn queued(checkpoints: &Checkpoints) -> Vec<(Checkout, Request)> {
    checkpoints.queued()
}

fn capture(label: &str) -> Request {
    Request::Capture {
        label: label.into(),
    }
}

#[test]
fn turns_starting_and_ending_queue_one_checkpoint_per_checkout() {
    use AgentStatus::*;
    let mut checkpoints = Checkpoints::default();
    // The first snapshot only records what agents are doing.
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Working, Working]),
    );
    assert!(queued(&checkpoints).is_empty());

    // p0 finishes; p1's workspace has no checkout, so nothing for it.
    let done = with([Done, Idle]);
    observe(&mut checkpoints, "local", &Host::Local, &done);
    assert_eq!(
        queued(&checkpoints),
        [(feature(), capture("Claude Code finished a turn"))]
    );
    // The same snapshot again is not a new transition.
    observe(&mut checkpoints, "local", &Host::Local, &done);
    assert_eq!(queued(&checkpoints).len(), 1);

    // A new turn before the first checkpoint ran merges into it.
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Working, Idle]),
    );
    assert_eq!(
        queued(&checkpoints),
        [(feature(), capture("Before Claude Code's turn"))]
    );
}

#[test]
fn permission_prompts_and_restarts_are_not_turns() {
    use AgentStatus::*;
    let mut checkpoints = Checkpoints::default();
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Working, Idle]),
    );
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Blocked, Idle]),
    );
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Working, Idle]),
    );
    assert!(queued(&checkpoints).is_empty(), "still the same turn");

    // A restarted daemon reports fresh statuses; no turn spans it.
    let mut restarted = (*with([Idle, Idle])).clone();
    restarted.boot_id = "another boot".into();
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &Arc::new(restarted),
    );
    assert!(queued(&checkpoints).is_empty());

    // Blocked, then given up on: the turn ended.
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Blocked, Idle]),
    );
    observe(&mut checkpoints, "local", &Host::Local, &with([Idle, Idle]));
    assert_eq!(queued(&checkpoints).len(), 1);
}

#[test]
fn endpoints_and_hosts_are_kept_apart() {
    use AgentStatus::*;
    let remote = Host::Ssh("me@box".into());
    let mut checkpoints = Checkpoints::default();
    observe(
        &mut checkpoints,
        "local",
        &Host::Local,
        &with([Working, Idle]),
    );
    observe(&mut checkpoints, "ssh:box", &remote, &with([Idle, Idle]));
    observe(&mut checkpoints, "local", &Host::Local, &with([Idle, Idle]));
    observe(&mut checkpoints, "ssh:box", &remote, &with([Idle, Idle]));
    assert_eq!(
        queued(&checkpoints),
        [(feature(), capture("Claude Code finished a turn"))]
    );

    observe(&mut checkpoints, "ssh:box", &remote, &with([Working, Idle]));
    assert_eq!(checkpoints.lanes.len(), 2);
    assert_eq!(checkpoints.lanes[&remote].queue[0].checkout.host, remote);
}

#[test]
fn checkouts_need_an_absolute_key_and_a_plain_branch() {
    assert!(Checkout::new(Host::Local, "/r/.git", Some("a/b")).is_some());
    assert!(Checkout::new(Host::Local, "r/.git", Some("main")).is_none());
    assert!(Checkout::new(Host::Local, "/r/.git", None).is_none());
    assert!(Checkout::new(Host::Local, "/r/.git", Some("")).is_none());
    assert!(Checkout::new(Host::Local, "/r/.git", Some("a\nb")).is_none());
}

#[test]
fn queues_are_bounded() {
    let mut checkpoints = Checkpoints::default();
    for index in 0..QUEUE_LIMIT + 5 {
        let checkout = Checkout::new(Host::Local, &format!("/r{index}/.git"), Some("main"));
        checkpoints.capture(checkout.unwrap(), "turn".into(), Default::default());
    }
    assert_eq!(queued(&checkpoints).len(), QUEUE_LIMIT);
    for index in 0..HOST_LIMIT + 5 {
        let host = Host::Ssh(format!("box{index}"));
        let checkout = Checkout::new(host, "/r/.git", Some("main")).unwrap();
        checkpoints.capture(checkout, "turn".into(), Default::default());
    }
    assert_eq!(checkpoints.lanes.len(), HOST_LIMIT);
}

fn checkpoint(id: &str, branch: &str) -> Checkpoint {
    Checkpoint {
        turn: None,
        id: id.into(),
        created: 0,
        label: "turn".into(),
        branch: Some(branch.into()),
        diff: Diff::default(),
    }
}

/// Finish the job a lane would have run, as its worker would answer.
fn answer(checkpoints: &mut Checkpoints, request: Request, answer: Answer) -> Vec<Restored> {
    let mut restored = Vec::new();
    let job = Job {
        boundary: Default::default(),
        checkout: feature(),
        request,
    };
    checkpoints.apply(job, answer, &mut restored);
    restored
}

#[test]
fn the_dialog_lists_first_and_restores_only_after_confirming() {
    let mut checkpoints = Checkpoints::default();
    checkpoints.capture(feature(), "turn".into(), Default::default());
    checkpoints.open(feature(), "repo".into(), "w4".into());
    assert_eq!(
        queued(&checkpoints)[0],
        (feature(), Request::List),
        "the list goes ahead of waiting checkpoints"
    );
    let view = checkpoints.view.as_ref().unwrap();
    assert_eq!(view.listing, Listing::Loading);

    answer(
        &mut checkpoints,
        Request::List,
        Answer::Listed(Ok(vec![
            checkpoint("2", "feature"),
            checkpoint("1", "elsewhere"),
        ])),
    );
    // Nothing is confirmed yet, and another branch's checkpoint never is.
    checkpoints.restore();
    assert_eq!(queued(&checkpoints).len(), 2);
    let view = checkpoints.view.as_mut().unwrap();
    view.confirming = Some("1".into());
    checkpoints.restore();
    assert!(!checkpoints.view.as_ref().unwrap().restoring);

    let view = checkpoints.view.as_mut().unwrap();
    view.selected = Some(0);
    view.confirming = Some("2".into());
    checkpoints.restore();
    assert!(checkpoints.view.as_ref().unwrap().restoring);
    assert_eq!(
        queued(&checkpoints)[0],
        (feature(), Request::Restore { id: "2".into() })
    );

    let restored = answer(
        &mut checkpoints,
        Request::Restore { id: "2".into() },
        Answer::Restored(Ok(())),
    );
    assert_eq!(restored.len(), 1);
    let view = checkpoints.view.as_ref().unwrap();
    assert!(!view.restoring && view.confirming.is_none());
    assert_eq!(view.selected, None, "a new list has nothing selected");
    assert_eq!(
        queued(&checkpoints)
            .iter()
            .filter(|(_, request)| *request == Request::List)
            .count(),
        1,
        "listed again, once"
    );
}

#[test]
fn a_restore_is_reported_after_its_dialog_closed_and_failures_show() {
    let mut checkpoints = Checkpoints::default();
    checkpoints.open(feature(), "repo".into(), "w4".into());
    answer(
        &mut checkpoints,
        Request::List,
        Answer::Listed(Err(Error::Checkout.into())),
    );
    assert!(matches!(
        checkpoints.view.as_ref().unwrap().listing,
        Listing::Failed(_)
    ));
    checkpoints.close();
    let restored = answer(
        &mut checkpoints,
        Request::Restore { id: "1".into() },
        Answer::Restored(Err(Error::Busy.into())),
    );
    assert!(matches!(
        restored.as_slice(),
        [Restored {
            result: Err(crate::Error::Checkpoint(Error::Busy)),
            ..
        }]
    ));
}

#[test]
fn a_capture_of_the_listed_checkout_refreshes_the_list() {
    let mut checkpoints = Checkpoints::default();
    answer(
        &mut checkpoints,
        capture("x"),
        Answer::Captured(Ok(Some("1".into()))),
    );
    assert!(queued(&checkpoints).is_empty(), "nobody is looking");
    checkpoints.open(feature(), "repo".into(), "w4".into());
    checkpoints.lanes.clear();
    answer(&mut checkpoints, capture("x"), Answer::Captured(Ok(None)));
    assert!(queued(&checkpoints).is_empty(), "nothing new to show");
    answer(
        &mut checkpoints,
        capture("x"),
        Answer::Captured(Ok(Some("2".into()))),
    );
    assert_eq!(queued(&checkpoints), [(feature(), Request::List)]);
}

#[test]
fn stamps_always_increase() {
    let mut checkpoints = Checkpoints {
        last_stamp: u128::from(u64::MAX),
        ..Checkpoints::default()
    };
    let first = checkpoints.stamp();
    let second = checkpoints.stamp();
    assert!(second > first);
    assert!(valid_id(&second));
}

#[test]
fn script_failures_name_their_cause() {
    assert_eq!(
        describe(&Error::Script(sheprd_client::Error::ScriptTimeout)),
        "Checkpoint Git commands failed: host script made no progress before its deadline"
    );
}

#[test]
fn git_runs_only_on_ssh_hosts_and_the_users_own_daemon() {
    let mut local_daemon_peer = false;
    let local = ConnectTarget::Local;
    let session = ConnectTarget::Session {
        name: "work".into(),
        development: false,
    };
    let ssh = ConnectTarget::Ssh {
        target: "me@box".into(),
        session: "default".into(),
    };
    let socket = ConnectTarget::Socket("/tmp/other.sock".into());
    let scriptable = cfg!(any(target_os = "linux", target_os = "macos"));
    assert_eq!(
        host_for(&local, local_daemon_peer),
        None,
        "not proven to be ours"
    );
    assert_eq!(
        host_for(&ssh, local_daemon_peer),
        scriptable.then(|| Host::Ssh("me@box".into()))
    );
    local_daemon_peer = true;
    for target in [&local, &session] {
        assert_eq!(
            host_for(target, local_daemon_peer),
            scriptable.then_some(Host::Local)
        );
    }
    assert_eq!(host_for(&socket, local_daemon_peer), None);
}

#[test]
fn chat_turns_require_the_same_pane_checkout_and_unambiguous_prompt() {
    use AgentStatus::*;
    let key = TurnKey {
        chat: 123,
        entry: 41,
    };
    for (other, linked) in [(false, true), (true, false)] {
        let mut checkpoints = Checkpoints::default();
        start_linked_turn(&mut checkpoints);
        checkpoints.bind_prompt("local", "p1", TurnKey { chat: 456, ..key });
        checkpoints.bind_prompt("remote", "p0", TurnKey { chat: 789, ..key });
        if other {
            checkpoints.bind_prompt("local", "p0", TurnKey { entry: 42, ..key });
        }
        observe(
            &mut checkpoints,
            "local",
            &Host::Local,
            &with([Blocked, Idle]),
        );
        observe(
            &mut checkpoints,
            "local",
            &Host::Local,
            &with([Working, Idle]),
        );
        observe(&mut checkpoints, "local", &Host::Local, &with([Done, Idle]));
        let end = &checkpoints.lanes[&Host::Local].queue[0];
        let expected = if linked {
            turns::Boundary::End(TurnLink {
                key,
                before: "10".into(),
            })
        } else {
            turns::Boundary::Other
        };
        assert_eq!(end.boundary, expected);
    }
}

#[test]
fn chat_turns_hide_pruned_interleaved_and_foreign_checkpoints() {
    let mut checkpoints = Checkpoints::default();
    checkpoints.track(Some(feature()));
    let mut after = checkpoint("30", "feature");
    after.diff.files = 1;
    after.turn = Some(TurnLink {
        key: TurnKey {
            chat: 123,
            entry: 41,
        },
        before: "10".into(),
    });
    let before = checkpoint("10", "feature");
    for (older, count) in [
        (vec![], 0),
        (vec![checkpoint("20", "feature"), before.clone()], 0),
        (vec![checkpoint("10", "other")], 0),
        (vec![before], 1),
    ] {
        let list = std::iter::once(after.clone()).chain(older).collect();
        answer(&mut checkpoints, Request::List, Answer::Listed(Ok(list)));
        assert_eq!(checkpoints.linked_turns(&feature(), 123).count(), count);
        assert_eq!(checkpoints.linked_turns(&feature(), 456).count(), 0);
    }
    checkpoints.track(None);
    assert_eq!(checkpoints.linked_turns(&feature(), 123).count(), 0);
}

#[test]
fn chat_turns_that_overlap_in_one_checkout_are_not_attributed_to_either_agent() {
    use AgentStatus::*;
    let mut checkpoints = Checkpoints::default();
    for statuses in [
        [Idle, Idle],
        [Working, Idle],
        [Working, Working],
        [Done, Working],
        [Done, Done],
    ] {
        let mut snapshot = with(statuses);
        Arc::make_mut(&mut snapshot).agents[1].workspace_id = "w4".into();
        observe(&mut checkpoints, "local", &Host::Local, &snapshot);
        let Some(lane) = checkpoints.lanes.get_mut(&Host::Local) else {
            continue;
        };
        let job = lane.queue.pop_front().unwrap();
        match job.boundary {
            turns::Boundary::Start(before) => {
                before.set("10".into()).unwrap();
                let pane = if statuses[1] == Working { "p1" } else { "p0" };
                checkpoints.bind_prompt(
                    "local",
                    pane,
                    TurnKey {
                        chat: 123,
                        entry: 41,
                    },
                );
            }
            turns::Boundary::End(_) => panic!("overlapping work is ambiguous"),
            turns::Boundary::Other => {}
        }
    }
}

fn start_linked_turn(checkpoints: &mut Checkpoints) {
    use AgentStatus::*;
    observe(checkpoints, "local", &Host::Local, &with([Idle, Idle]));
    observe(checkpoints, "local", &Host::Local, &with([Working, Idle]));
    bind_baseline(checkpoints);
}

fn bind_baseline(checkpoints: &mut Checkpoints) {
    let start = checkpoints
        .lanes
        .get_mut(&Host::Local)
        .unwrap()
        .queue
        .pop_front()
        .unwrap();
    let turns::Boundary::Start(before) = start.boundary else {
        panic!("missing start")
    };
    before.set("10".into()).unwrap();
    checkpoints.bind_prompt(
        "local",
        "p0",
        TurnKey {
            chat: 123,
            entry: 41,
        },
    );
}

fn finish_linked_turn(checkpoints: &mut Checkpoints) {
    use AgentStatus::*;
    observe(checkpoints, "local", &Host::Local, &with([Done, Idle]));
}

fn queued_link(checkpoints: &Checkpoints) -> bool {
    let job = checkpoints.lanes[&Host::Local].queue.back().unwrap();
    assert!(matches!(job.request, Request::Capture { .. }));
    matches!(job.boundary, turns::Boundary::End(_))
}

#[test]
fn an_agent_already_working_at_connection_prevents_links_in_the_same_watch() {
    use AgentStatus::*;
    for status in [Working, Blocked] {
        let mut checkpoints = Checkpoints::default();
        for current in [Idle, Working, Done] {
            let mut snapshot = with([current, status]);
            Arc::make_mut(&mut snapshot).agents[1].workspace_id = "w4".into();
            observe(&mut checkpoints, "local", &Host::Local, &snapshot);
            if current == Idle {
                assert!(checkpoints.queued().is_empty());
            }
            if current == Working {
                bind_baseline(&mut checkpoints);
            }
        }
        assert!(!queued_link(&checkpoints));
    }
}

#[test]
fn overlap_across_daemons_is_scoped_to_the_checkout_and_survives_disconnect() {
    use AgentStatus::*;
    for (host, branch, overlaps) in [
        (Host::Local, "feature", true),
        (Host::Local, "main", false),
        (Host::Ssh("box".into()), "feature", false),
    ] {
        for other_first in [true, false] {
            let mut checkpoints = Checkpoints::default();
            let mut other = with([Working, Idle]);
            Arc::make_mut(&mut other).workspaces[4].branch = Some(branch.into());
            if other_first {
                observe(&mut checkpoints, "local/herdr-2", &host, &other);
            }
            start_linked_turn(&mut checkpoints);
            if !other_first {
                observe(&mut checkpoints, "local/herdr-2", &host, &other);
            }
            checkpoints.retain_endpoints(|endpoint| endpoint == "local");
            finish_linked_turn(&mut checkpoints);
            assert_eq!(queued_link(&checkpoints), !overlaps);
        }
    }
}

#[test]
fn a_new_watch_can_invalidate_a_finish_waiting_to_capture_files() {
    use AgentStatus::*;
    let mut checkpoints = Checkpoints::default();
    start_linked_turn(&mut checkpoints);
    finish_linked_turn(&mut checkpoints);
    assert!(queued_link(&checkpoints));
    observe(
        &mut checkpoints,
        "local/herdr-2",
        &Host::Local,
        &with([Working, Idle]),
    );
    assert!(!queued_link(&checkpoints));
}
