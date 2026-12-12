#![allow(clippy::unwrap_used)]

use super::Phase;
use crate::{
    NavigationTarget, SheprdWindow,
    dialog_input::DialogInput,
    endpoint::LOCAL,
    menu::{Page, WorkspaceAction},
    sidebar::layout_tests::{fixture_window, snapshot},
    window::MockPeer,
    worktree_landing::{Landing, Remembered},
    worktree_scripts::tests::connect,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn peer() -> MockPeer {
    MockPeer::advertising(&["worktree.create", "worktree.list", "worktree.open"])
}

/// Open the New worktree dialog on `w3` of a window connected to `peer`,
/// with `branch` typed, and submit it.
fn submit(
    view: &mut SheprdWindow,
    peer: &MockPeer,
    branch: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<SheprdWindow>,
) {
    connect(view, peer, cx);
    Arc::make_mut(view.live.snapshot.as_mut().unwrap()).workspaces = snapshot(7).workspaces;
    view.open_workspace_menu("w3", Default::default(), window, cx);
    view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
    view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
    view.menu.input = Some(DialogInput::new(branch.into()));
    view.submit_workspace_dialog(window, cx);
}

fn phases(view: &SheprdWindow) -> Vec<Phase> {
    view.creations
        .under(LOCAL, "w3")
        .map(|item| item.phase().clone())
        .collect()
}

/// The request the connection's creation slot waits on.
fn waiting(view: &SheprdWindow) -> Option<String> {
    let inbox = view.endpoints[0].connection.inbox.lock().unwrap();
    inbox.creation_response.as_ref().map(|(id, _)| id.clone())
}

/// Answer the creation slot's request with `answer`, on the wire, which
/// frees Herdr's one request lease, and as projecting the mailbox does.
fn answer(view: &mut SheprdWindow, peer: &mut MockPeer, request: &Value, mut answer: Value) {
    let id = request["id"].as_str().unwrap().to_owned();
    assert_eq!(waiting(view).as_deref(), Some(id.as_str()));
    answer["id"] = id.clone().into();
    peer.respond("boot-v1", &id, &answer);
    view.live.creation_response = Some((id, Some(Ok(answer))));
}

/// The next request named `method`. The listings the dialog asks for when
/// it opens are answered on the way: Herdr takes one request at a time.
fn next(peer: &mut MockPeer, method: &str) -> Value {
    loop {
        let request = peer.request();
        if request["method"] == method {
            return request;
        }
        let id = request["id"].as_str().unwrap();
        peer.respond("boot-v1", id, &json!({"id": id, "result": {}}));
    }
}

fn created() -> Value {
    json!({"result": {"type": "worktree_created",
        "workspace": {"workspace_id": "w6"}, "root_pane": {"pane_id": "p9"}}})
}

/// The dialog closes as soon as Herdr is asked, without fencing input or
/// moving Herdr's focus; the sidebar row follows the creation, the window
/// follows the checkout once Herdr answers, and the row goes once the
/// checkout's own row is listed.
#[gpui::test]
fn submitting_closes_the_dialog_and_the_sidebar_follows_the_creation(
    cx: &mut gpui::TestAppContext,
) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        Remembered::record(Landing::Agent(crate::teleport::AgentKind::Codex), cx);
        view.update(cx, |view, cx| {
            submit(view, &peer, "feature", window, cx);
            assert!(view.menu.page.is_none(), "the dialog waits for nothing");
            assert!(view.menu.error.is_none() && view.local_error.is_none());
            assert!(view.live.activation.is_none(), "no input fence");
            assert_eq!(phases(view), [Phase::Creating]);
            assert_eq!(
                view.creations.under(LOCAL, "w3").next().unwrap().label(),
                "feature"
            );
        });
    });
    let request = next(&mut peer, "worktree.create");
    assert_eq!(request["params"]["branch"], "feature");
    assert_eq!(request["params"]["focus"], false);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            // No dialog's slot holds it, so a dialog opened meanwhile
            // cannot take its answer.
            assert!(view.live.dialog_response.is_none());
            view.poll_creations(window, cx);
            assert_eq!(phases(view), [Phase::Creating]);
            answer(view, &mut peer, &request, created());
            view.poll_creations(window, cx);
            assert!(matches!(
                phases(view).as_slice(),
                [Phase::Ready { workspace, .. }] if workspace == "w6"
            ));
            assert_eq!(
                view.pending_navigation,
                Some(NavigationTarget::Pane("p9".into()))
            );
            let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            let mut listed = snapshot.workspaces[0].clone();
            listed.workspace_id = "w6".into();
            snapshot.workspaces.push(listed);
            view.poll_creations(window, cx);
            assert!(phases(view).is_empty());
        });
        // The checkout's own row shows the creation done for a few seconds.
        let shown = crate::space_progress::SpaceProgress::of(cx)
            .and_then(|all| all.get(LOCAL, "w6", std::time::Instant::now()))
            .map(|progress| progress.state);
        assert_eq!(
            shown,
            Some(crate::control::protocol::work::ProgressState::Done)
        );
    });
}

/// A user who moved elsewhere while Git ran stays where they are.
#[gpui::test]
fn a_ready_checkout_does_not_pull_the_user_away(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
    });
    let request = next(&mut peer, "worktree.create");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            Arc::make_mut(view.live.snapshot.as_mut().unwrap()).focused_workspace_id =
                Some("elsewhere".into());
            answer(view, &mut peer, &request, created());
            view.poll_creations(window, cx);
            assert!(matches!(phases(view).as_slice(), [Phase::Ready { .. }]));
            assert!(view.pending_navigation.is_none());
        });
    });
}

/// Moving to another tab or pane of the same workspace while Git runs is
/// moving away too: the user stays where they are.
#[gpui::test]
fn a_ready_checkout_leaves_a_user_on_another_tab_or_pane_alone(cx: &mut gpui::TestAppContext) {
    for moved in ["tab", "pane"] {
        let mut peer = peer();
        let (view, cx) = cx.add_window_view(fixture_window);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
        });
        let request = next(&mut peer, "worktree.create");
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
                match moved {
                    "tab" => snapshot.focused_tab_id = Some("another-tab".into()),
                    _ => snapshot.focused_pane_id = Some("another-pane".into()),
                }
                answer(view, &mut peer, &request, created());
                view.poll_creations(window, cx);
                assert!(
                    matches!(phases(view).as_slice(), [Phase::Ready { .. }]),
                    "{moved}"
                );
                assert!(view.pending_navigation.is_none(), "{moved}");
            });
        });
    }
}

/// Lists `id` in the window's snapshot, as the daemon does once a checkout
/// is ready.
fn list_workspace(view: &mut SheprdWindow, id: &str) {
    let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
    if !snapshot
        .workspaces
        .iter()
        .any(|listed| listed.workspace_id == id)
    {
        let mut listed = snapshot.workspaces[0].clone();
        listed.workspace_id = id.into();
        snapshot.workspaces.push(listed);
    }
}

fn progress_on(
    cx: &gpui::App,
    workspace: &str,
) -> Option<crate::control::protocol::work::ProgressState> {
    crate::space_progress::SpaceProgress::of(cx)
        .and_then(|all| all.get(LOCAL, workspace, std::time::Instant::now()))
        .map(|progress| progress.state)
}

/// Progress an agent already reports on the new checkout is theirs: the
/// creation's "done" never replaces it.
#[gpui::test]
fn a_creation_keeps_progress_an_agent_already_reports(cx: &mut gpui::TestAppContext) {
    use crate::control::protocol::work::{Progress, ProgressState};
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
    });
    let request = next(&mut peer, "worktree.create");
    let running = ProgressState::Running { percent: 40 };
    cx.update(|window, cx| {
        crate::space_progress::SpaceProgress::update(cx, |all| {
            all.set(
                LOCAL,
                "w6",
                Some(Progress {
                    state: running,
                    label: None,
                }),
                std::time::Instant::now(),
            )
        });
        view.update(cx, |view, cx| {
            answer(view, &mut peer, &request, created());
            view.poll_creations(window, cx);
            list_workspace(view, "w6");
            view.poll_creations(window, cx);
            assert!(phases(view).is_empty());
        });
        assert_eq!(progress_on(cx, "w6"), Some(running));
    });
}

/// A refusal shows in the row; Retry asks Herdr again with the same
/// request, and Dismiss forgets the row.
#[gpui::test]
fn a_refusal_shows_in_the_row_until_retried_or_dismissed(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "", window, cx));
    });
    let first = next(&mut peer, "worktree.create");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(
                view,
                &mut peer,
                &first,
                json!({"error": {"code": "worktree_create_failed", "message": "disk full"}}),
            );
            view.poll_creations(window, cx);
            assert!(matches!(
                phases(view).as_slice(),
                [Phase::Failed(error)] if error.contains("disk full")
            ));
            // An unnamed branch cannot be checked out elsewhere, so nothing
            // was listed in search of it.
            assert!(waiting(view).is_none());
            let key = view.creations.under(LOCAL, "w3").next().unwrap().key();
            view.retry_creation(key, cx);
            assert_eq!(phases(view), [Phase::Creating]);
        });
    });
    let second = next(&mut peer, "worktree.create");
    assert_eq!(second["params"], first["params"]);
    assert_ne!(second["id"], first["id"]);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let key = view.creations.under(LOCAL, "w3").next().unwrap().key();
            view.dismiss_creation(key, cx);
            assert!(phases(view).is_empty());
            assert!(waiting(view).is_none());
        });
    });
}

/// The connection holds one creation answer at a time, so a second creation
/// on the same device is refused in its dialog until the first is answered.
#[gpui::test]
fn one_creation_waits_on_a_device_at_a_time(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            submit(view, &peer, "first", window, cx);
            view.open_workspace_menu("w3", Default::default(), window, cx);
            view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
            view.menu.input = Some(DialogInput::new("second".into()));
            view.submit_workspace_dialog(window, cx);
            assert_eq!(
                view.menu.page,
                Some(Page::Dialog(WorkspaceAction::NewWorktree))
            );
            assert_eq!(
                view.menu.error.as_deref(),
                Some(crate::Error::CreationBusy.to_string().as_str())
            );
            assert_eq!(view.creations.under(LOCAL, "w3").count(), 1);
        });
    });
    assert_eq!(
        next(&mut peer, "worktree.create")["params"]["branch"],
        "first"
    );
}

/// A daemon that restarted never answers the old request.
#[gpui::test]
fn a_restarted_daemon_fails_the_creation(cx: &mut gpui::TestAppContext) {
    let peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            submit(view, &peer, "feature", window, cx);
            Arc::make_mut(view.live.snapshot.as_mut().unwrap()).boot_id = "boot-v2".into();
            view.poll_creations(window, cx);
            assert!(matches!(phases(view).as_slice(), [Phase::Failed(_)]));
        });
    });
}

fn listing(branch: &str) -> Value {
    json!({"result": {"type": "worktree_list",
        "source": {"repo_key": "/repo/.git", "repo_name": "repo", "source_workspace_id": "w3"},
        "worktrees": [{"path": "/repo/existing", "branch": branch, "label": "existing",
            "is_bare": false, "is_prunable": false, "is_detached": false,
            "open_workspace_id": "w4"}]
    }})
}

/// Git refuses a branch checked out elsewhere: that checkout is found and
/// opened instead, still without moving Herdr's focus, and it starts no
/// new agent. A failed pull is reported, never fatal.
#[gpui::test]
fn a_branch_checked_out_elsewhere_is_reused(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
    });
    let create = next(&mut peer, "worktree.create");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(
                view,
                &mut peer,
                &create,
                json!({"error": {"code": "worktree_create_failed",
                    "message": "'feature' is already checked out"}}),
            );
            view.poll_creations(window, cx);
            assert_eq!(phases(view), [Phase::Reusing]);
        });
    });
    let list = next(&mut peer, "worktree.list");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(view, &mut peer, &list, listing("feature"));
            view.poll_creations(window, cx);
            // No request is out while the checkout is pulled, but the device
            // stays reserved: the opening that follows needs the slot.
            view.open_workspace_menu("w3", Default::default(), window, cx);
            view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
            view.menu.input = Some(DialogInput::new("second".into()));
            view.submit_workspace_dialog(window, cx);
            assert_eq!(
                view.menu.error.as_deref(),
                Some(crate::Error::CreationBusy.to_string().as_str())
            );
            view.dismiss_menu(window, cx);
        });
    });
    // The pull runs off the UI thread; this socket names no host to pull on.
    cx.run_until_parked();
    let open = next(&mut peer, "worktree.open");
    assert_eq!(open["params"]["path"], "/repo/existing");
    assert_eq!(open["params"]["focus"], false);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(
                view,
                &mut peer,
                &open,
                json!({"result": {"type": "worktree_opened",
                    "workspace": {"workspace_id": "w4"}}}),
            );
            view.poll_creations(window, cx);
            assert!(matches!(
                phases(view).as_slice(),
                [Phase::Ready { workspace, .. }] if workspace == "w4"
            ));
            list_workspace(view, "w4");
            view.poll_creations(window, cx);
            assert!(phases(view).is_empty());
        });
        // A reused checkout was not made now, so its row shows no "done".
        assert_eq!(progress_on(cx, "w4"), None);
    });
}

/// With no checkout of the branch listed, Git's own refusal stands: a
/// checkout is never guessed.
#[gpui::test]
fn a_refused_branch_with_no_checkout_keeps_the_refusal(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
    });
    let create = next(&mut peer, "worktree.create");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(
                view,
                &mut peer,
                &create,
                json!({"error": {"code": "worktree_create_failed", "message": "refused"}}),
            );
            view.poll_creations(window, cx);
        });
    });
    let list = next(&mut peer, "worktree.list");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(view, &mut peer, &list, listing("feature-2"));
            view.poll_creations(window, cx);
            assert!(matches!(
                phases(view).as_slice(),
                [Phase::Failed(error)] if error == "worktree_create_failed: refused"
            ));
            let key = view.creations.under(LOCAL, "w3").next().unwrap().key();
            view.retry_creation(key, cx);
        });
    });
    // Retrying keeps what to reuse: the same refusal looks for it again.
    let create = next(&mut peer, "worktree.create");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            answer(
                view,
                &mut peer,
                &create,
                json!({"error": {"code": "worktree_create_failed", "message": "refused"}}),
            );
            view.poll_creations(window, cx);
            assert_eq!(phases(view), [Phase::Reusing]);
        });
    });
    assert_eq!(next(&mut peer, "worktree.list")["method"], "worktree.list");
}

/// A creation failed by a reconnect can be retried on the new connection,
/// once the workspace it came from still names the same repository.
#[gpui::test]
fn a_creation_lost_to_a_reconnect_can_be_retried(cx: &mut gpui::TestAppContext) {
    let mut peer = peer();
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| submit(view, &peer, "feature", window, cx));
    });
    let first = next(&mut peer, "worktree.create");
    peer.respond(
        "boot-v1",
        first["id"].as_str().unwrap(),
        &json!({"id": first["id"], "result": {}}),
    );
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.endpoints[0].generation += 1;
            view.poll_creations(window, cx);
            assert!(matches!(phases(view).as_slice(), [Phase::Failed(_)]));
            let key = view.creations.under(LOCAL, "w3").next().unwrap().key();
            view.retry_creation(key, cx);
            assert_eq!(phases(view), [Phase::Creating]);
        });
    });
    let second = next(&mut peer, "worktree.create");
    assert_eq!(second["params"], first["params"]);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            // Answers on the new connection are followed.
            answer(view, &mut peer, &second, created());
            view.poll_creations(window, cx);
            assert!(matches!(phases(view).as_slice(), [Phase::Ready { .. }]));
        });
    });
}
