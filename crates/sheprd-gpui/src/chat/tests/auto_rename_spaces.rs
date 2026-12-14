//! `[chat] auto_rename_spaces`: background space renaming after an agent round
//! trip (waiting up to 3 round trips if the context is not enough yet),
//! without sending anything to the ACP chat.

use super::{
    overlay::{attach_with, poll},
    *,
};
use crate::{SheprdWindow, sidebar::layout_tests::fixture_window, window::MockPeer};
use gpui::{Entity, TestAppContext, VisualTestContext};
use sheprd_chat_protocol::{Command, TurnEnd, TurnSummary, naming::SpaceName};
use sheprd_client::ConnectTarget;
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

const ENDPOINT: &str = "0123456789abcdef0123456789abcdef";

type ChatExcerpts = Vec<(String, String)>;

fn open_with_rename(
    cx: &mut TestAppContext,
) -> (Entity<SheprdWindow>, MockPeer, &mut VisualTestContext) {
    let peer = MockPeer::advertising(&["workspace.rename"]);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.acp_chats = true;
        peer.prepare(&mut view, cx);
        view.endpoints[0].connection.target = ConnectTarget::Local;
        view.live.local_daemon_peer = true;
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        snapshot.product_announcement = None;
        snapshot.config_diagnostic = None;
        snapshot.agents[0].tokens = vec![(sheprd_chat_protocol::TOKEN.into(), ENDPOINT.into())];
        window.focus(&view.focus, cx);
        view
    });
    (view, peer, cx)
}

fn configure(view: &Entity<SheprdWindow>, enabled: bool, cx: &mut VisualTestContext) {
    view.update(cx, |view, _| {
        view.config.chat.auto_rename_spaces = enabled;
    });
}

fn user(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            files: 0,
            guest: None,
            note: None,
            text: text.into(),
        },
    }
}

fn turn_done(id: u64) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Turn(TurnSummary {
            patch: None,
            duration_ms: 10,
            ended_ms: None,
            end: TurnEnd::Done,
            tokens: None,
        }),
    }
}

fn turn_cancelled(id: u64) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Turn(TurnSummary {
            patch: None,
            duration_ms: 10,
            ended_ms: None,
            end: TurnEnd::Cancelled,
            tokens: None,
        }),
    }
}

fn exchange(base: u64, prompt: &str, reply: &str) -> Vec<Entry> {
    vec![
        user(base, prompt),
        agent(base + 1, reply),
        turn_done(base + 2),
    ]
}

fn poll_all(view: &Entity<SheprdWindow>, program: &Program, cx: &mut VisualTestContext) {
    poll(view, program, cx);
    view.update(cx, |view, cx| view.poll_auto_rename_spaces(cx));
    cx.run_until_parked();
}

/// Sends a marker command on the chat stream and asserts it is the very first
/// command received, proving automatic renaming sent nothing to the ACP agent.
fn assert_acp_untouched(
    view: &Entity<SheprdWindow>,
    stream: &mut Peer,
    cx: &mut VisualTestContext,
) {
    view.update(cx, |view, cx| view.chat_send("w1:p1", Command::Cancel, cx));
    match read(stream) {
        Some(ClientMessage::Command {
            command: Command::Cancel,
            ..
        }) => {}
        other => panic!("expected only Cancel marker on ACP stream, got {other:?}"),
    }
}

#[gpui::test]
fn renames_unnamed_herdr_space_after_first_round_trip_without_touching_acp(
    cx: &mut TestAppContext,
) {
    let (view, mut peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let seen_chats: Arc<Mutex<Vec<ChatExcerpts>>> = Arc::default();
    let recorded = seen_chats.clone();
    view.update(cx, |view, _| {
        view.auto_rename
            .set_runner_for_test(Arc::new(move |chats, _| {
                recorded.lock().unwrap().push(chats);
                Ok(SpaceName::Name("Fix auth redirect".into()))
            }));
    });

    // Attach with 0 round trips first.
    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);
    assert!(seen_chats.lock().unwrap().is_empty());

    // A cancelled turn and an in-flight user prompt do not count as a completed round trip.
    let mut entries = vec![
        user(1, "Never mind"),
        turn_cancelled(2),
        user(3, "Investigate login"),
    ];
    send(&mut stream, &snapshot(cursor(1, 1), entries.clone()));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
        })
    });
    assert!(
        seen_chats.lock().unwrap().is_empty(),
        "must not rename before 1 completed round trip"
    );

    // Completing the 1st round trip triggers background rename immediately.
    entries.push(agent(4, "Checking OAuth callback."));
    entries.push(turn_done(5));
    send(&mut stream, &snapshot(cursor(1, 2), entries.clone()));
    wait_until(|| {
        poll_all(&view, &program, cx);
        !seen_chats.lock().unwrap().is_empty()
            && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    let request = peer.request();
    assert_eq!(request["method"], "workspace.rename");
    assert_eq!(request["params"]["workspace_id"], "w1");
    assert_eq!(request["params"]["label"], "Fix auth redirect");

    // The background runner received the session excerpt, and ACP saw nothing.
    let calls = seen_chats.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(calls[0][0].1.contains("Investigate login"));
    drop(calls);
    assert_acp_untouched(&view, &mut stream, cx);

    // A 2nd round trip never re-triggers renaming for the same space.
    entries.extend(exchange(6, "Add regression test", "Added tests."));
    send(&mut stream, &snapshot(cursor(1, 3), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 3))
        })
    });
    assert_eq!(seen_chats.lock().unwrap().len(), 1);
}

#[gpui::test]
fn waits_for_next_round_trip_on_not_enough_context(cx: &mut TestAppContext) {
    let (view, mut peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let seen_chats: Arc<Mutex<Vec<ChatExcerpts>>> = Arc::default();
    let recorded = seen_chats.clone();
    view.update(cx, |view, _| {
        view.auto_rename
            .set_runner_for_test(Arc::new(move |chats, _| {
                let mut log = recorded.lock().unwrap();
                log.push(chats);
                if log.len() == 1 {
                    Ok(SpaceName::NotEnoughContext)
                } else {
                    Ok(SpaceName::Name("Fix OAuth redirect".into()))
                }
            }));
    });

    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);

    // Turn 1 is a generic greeting -> background agent replies NONE.
    let mut entries = exchange(1, "hi", "Hello! How can I help?");
    send(&mut stream, &snapshot(cursor(1, 1), entries.clone()));
    wait_until(|| {
        poll_all(&view, &program, cx);
        seen_chats.lock().unwrap().len() == 1
            && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    // Polling repeatedly at 1 round trip does not retry yet.
    poll_all(&view, &program, cx);
    poll_all(&view, &program, cx);
    assert_eq!(seen_chats.lock().unwrap().len(), 1);

    // Turn 2 adds real context -> retries and renames the space.
    entries.extend(exchange(
        4,
        "Fix OAuth redirect URI validation",
        "Updated redirect validation.",
    ));
    send(&mut stream, &snapshot(cursor(1, 2), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        seen_chats.lock().unwrap().len() == 2
            && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    let request = peer.request();
    assert_eq!(request["method"], "workspace.rename");
    assert_eq!(request["params"]["workspace_id"], "w1");
    assert_eq!(request["params"]["label"], "Fix OAuth redirect");
    let calls = seen_chats.lock().unwrap();
    assert!(calls[1][0].1.contains("Fix OAuth redirect URI validation"));
}

#[gpui::test]
fn stops_retrying_after_three_not_enough_context_answers(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(SpaceName::NotEnoughContext)
        }));
    });

    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);

    let mut entries = Vec::new();
    for turn in 1..=3u64 {
        entries.extend(exchange(turn * 3, "ping", "pong"));
        send(&mut stream, &snapshot(cursor(1, turn), entries.clone()));
        wait_until(|| {
            poll_all(&view, &program, cx);
            calls.load(Ordering::SeqCst) == turn as usize
                && !view.read_with(cx, |v, _| v.auto_rename.is_running())
        });
    }

    // 4th round trip does not retry after 3 NONE attempts settled the space.
    entries.extend(exchange(12, "Real task now", "Done."));
    send(&mut stream, &snapshot(cursor(1, 4), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 4))
        })
    });
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[gpui::test]
fn manual_rename_while_deferred_cancels_future_retries(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(SpaceName::NotEnoughContext)
        }));
    });

    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);

    let mut entries = exchange(1, "hi", "hello");
    send(&mut stream, &snapshot(cursor(1, 1), entries.clone()));
    wait_until(|| {
        poll_all(&view, &program, cx);
        calls.load(Ordering::SeqCst) == 1 && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    // User manually renames w1 while auto-rename is waiting for round trip 2.
    let (endpoint_id, boot_id) = view.read_with(cx, |view, _| {
        (
            view.endpoints[view.selected_endpoint].id.clone(),
            view.live.snapshot.as_ref().unwrap().boot_id.clone(),
        )
    });
    view.update(cx, |view, cx| {
        view.note_manual_herdr_rename(&endpoint_id, &boot_id, "w1", cx);
    });

    entries.extend(exchange(4, "Fix login", "Fixed."));
    send(&mut stream, &snapshot(cursor(1, 2), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 2))
        })
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[gpui::test]
fn skips_disabled_custom_named_and_preexisting_spaces(cx: &mut TestAppContext) {
    // 1. Disabled by default: never runs even after a completed round trip.
    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(SpaceName::Name("Should not run".into()))
        }));
    });
    let entries = exchange(1, "one", "r1");
    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);
    send(&mut stream, &snapshot(cursor(1, 1), entries.clone()));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
        })
    });
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 2. Turning the setting on when a space ALREADY has a completed round trip
    // does not retroactively rename that pre-existing space.
    configure(&view, true, cx);
    poll_all(&view, &program, cx);
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // 3. A workspace with custom_label = true is never auto-renamed.
    configure(&view, false, cx);
    poll_all(&view, &program, cx);
    view.update(cx, |view, _| {
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        snapshot
            .workspaces
            .iter_mut()
            .find(|w| w.workspace_id == "w1")
            .unwrap()
            .custom_label = true;
    });
    configure(&view, true, cx);
    send(&mut stream, &snapshot(cursor(1, 2), vec![]));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 2))
        })
    });
    send(&mut stream, &snapshot(cursor(1, 3), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 3))
        })
    });
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[gpui::test]
fn turning_off_setting_cancels_in_flight_rename(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let seen_cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_out = seen_cancelled.clone();
    view.update(cx, |view, _| {
        view.auto_rename
            .set_runner_for_test(Arc::new(move |_, cancelled| {
                cancelled_out.store(cancelled.load(Ordering::Acquire), Ordering::Release);
                Ok(SpaceName::Name("Late background name".into()))
            }));
    });

    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);

    let entries = exchange(1, "one", "r1");
    send(&mut stream, &snapshot(cursor(1, 1), entries));
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
        })
    });
    // Start the background job without draining the background executor yet.
    view.update(cx, |view, cx| view.poll_auto_rename_spaces(cx));
    assert!(view.read_with(cx, |v, _| v.auto_rename.is_running()));

    // Turning off the setting drops the in-flight handle and flags cancellation.
    configure(&view, false, cx);
    view.update(cx, |view, cx| view.poll_auto_rename_spaces(cx));
    assert!(!view.read_with(cx, |v, _| v.auto_rename.is_running()));

    cx.run_until_parked();
    assert!(seen_cancelled.load(Ordering::Acquire));
}

fn setup_kept_space_with_core_chat(
    view: &Entity<SheprdWindow>,
    tid: &sheprd_backend::TerminalId,
    endpoint: &str,
    cx: &mut VisualTestContext,
) -> (crate::browser::Scope, String) {
    use crate::{
        browser::{Location, Store},
        core_terminals::panes::Panes,
    };
    use sheprd_backend::{RunState, TerminalInfo};
    use sheprd_client::protocol::AgentStatus;
    use std::collections::BTreeMap;

    view.update(cx, |view, cx| {
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        snapshot.agents[0].tokens.clear();
        let scope = crate::browser::scope(&view.endpoints[view.selected_endpoint]);
        let space_id = Store::update(cx, |store| {
            store.keep_workspace(&scope, "my-repo", "/tmp/my-repo", false)
        })
        .unwrap();
        let location = Location::CoreTerminal {
            panes: Panes::single(tid.clone()),
            active: Some(tid.clone()),
            observe: false,
            name: None,
            names: BTreeMap::new(),
            zoomed: None,
        };
        let tab_id = Store::update(cx, |store| {
            store.open(scope.clone(), &space_id, Some(location), None)
        })
        .unwrap();
        let info = TerminalInfo {
            agent: AgentStatus::Unknown,
            cwd: None,
            foreground: Some(sheprd_backend::Process {
                name: "sheprd-acp".into(),
                pid: 99,
                argv: vec!["sheprd-acp".into()],
            }),
            id: tid.clone(),
            labels: BTreeMap::from([(sheprd_chat_protocol::TOKEN.to_owned(), endpoint.to_owned())]),
            name: None,
            reporter: None,
            state: RunState::Running,
            title: None,
        };
        view.core_terminals
            .show_for_test(tab_id, Panes::single(tid.clone()), false, vec![info]);
        (scope, space_id)
    })
}

#[gpui::test]
fn kept_space_renames_in_store_after_first_round_trip(cx: &mut TestAppContext) {
    use crate::browser::Store;
    use sheprd_backend::TerminalId;

    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let tid = TerminalId::new("t-auto").unwrap();
    let (scope, space_id) =
        setup_kept_space_with_core_chat(&view, &tid, "fedcba9876543210fedcba9876543210", cx);
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            Ok(SpaceName::Name("Auto named space".into()))
        }));
    });

    poll(&view, &program, cx);
    let (mut stream, _) = program.accept();
    send(&mut stream, &welcome());
    send(&mut stream, &snapshot(cursor(1, 0), vec![]));
    let key = core_pane::key(&tid);
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).is_some_and(|pane| pane.attached())
        })
    });

    let entries = exchange(1, "Design API", "Drafted routes.");
    send(&mut stream, &snapshot(cursor(1, 1), entries));
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).unwrap().session.since() == Some(cursor(1, 1))
        }) && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    let renamed = cx.update(|_, cx| {
        cx.global::<Store>()
            .kept_workspace(&scope, &space_id)
            .map(|w| (w.label.clone(), w.custom))
    });
    assert_eq!(renamed, Some(("Auto named space".into(), true)));
}

#[gpui::test]
fn manual_rename_while_background_job_is_running_is_not_overwritten(cx: &mut TestAppContext) {
    use crate::browser::Store;
    use sheprd_backend::TerminalId;

    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let tid = TerminalId::new("t-race").unwrap();
    let (scope, space_id) =
        setup_kept_space_with_core_chat(&view, &tid, "0123456789abcdef0123456789abcde0", cx);
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            Ok(SpaceName::Name("Stale auto name".into()))
        }));
    });

    poll(&view, &program, cx);
    let (mut stream, _) = program.accept();
    send(&mut stream, &welcome());
    send(&mut stream, &snapshot(cursor(1, 0), vec![]));
    let key = core_pane::key(&tid);
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).is_some_and(|pane| pane.attached())
        })
    });

    let entries = exchange(1, "one", "r1");
    send(&mut stream, &snapshot(cursor(1, 1), entries));
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).unwrap().session.since() == Some(cursor(1, 1))
        })
    });
    // Start the background job, then manually rename before it finishes.
    view.update(cx, |view, cx| view.poll_auto_rename_spaces(cx));
    assert!(view.read_with(cx, |v, _| v.auto_rename.is_running()));
    cx.update(|_, cx| {
        assert!(Store::update(cx, |store| {
            store.rename_kept(&scope, &space_id, "My manual name")
        }));
    });

    cx.run_until_parked();
    assert!(!view.read_with(cx, |v, _| v.auto_rename.is_running()));
    let kept = cx.update(|_, cx| {
        cx.global::<Store>()
            .kept_workspace(&scope, &space_id)
            .map(|w| (w.label.clone(), w.custom))
    });
    assert_eq!(kept, Some(("My manual name".into(), true)));
}

#[gpui::test]
fn manual_herdr_rename_cancels_in_flight_auto_rename_before_snapshot_arrives(
    cx: &mut TestAppContext,
) {
    let (view, mut peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let seen_cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_out = seen_cancelled.clone();
    view.update(cx, |view, _| {
        view.auto_rename
            .set_runner_for_test(Arc::new(move |_, cancelled| {
                cancelled_out.store(cancelled.load(Ordering::Acquire), Ordering::Release);
                Ok(SpaceName::Name("Stale auto name".into()))
            }));
    });

    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), vec![]), cx);
    poll_all(&view, &program, cx);

    let entries = exchange(1, "one", "r1");
    send(&mut stream, &snapshot(cursor(1, 1), entries));
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
        })
    });
    // Start background job without draining background executor yet.
    view.update(cx, |view, cx| view.poll_auto_rename_spaces(cx));
    assert!(view.read_with(cx, |v, _| v.auto_rename.is_running()));

    // User manually renames w1 before the daemon sends an updated snapshot
    // (so `custom_label` is still false in `view.live.snapshot`).
    let (endpoint_id, boot_id) = view.read_with(cx, |view, _| {
        (
            view.endpoints[view.selected_endpoint].id.clone(),
            view.live.snapshot.as_ref().unwrap().boot_id.clone(),
        )
    });
    view.update(cx, |view, cx| {
        view.endpoints[view.selected_endpoint]
            .connection
            .handle
            .as_ref()
            .unwrap()
            .request(
                &boot_id,
                sheprd_client::Method::WorkspaceRename,
                serde_json::json!({"workspace_id": "w1", "label": "Manual name"}),
            )
            .unwrap();
        view.note_manual_herdr_rename(&endpoint_id, &boot_id, "w1", cx);
    });
    assert!(!view.read_with(cx, |v, _| v.auto_rename.is_running()));

    // Let the background task finish; it must see cancellation and never queue
    // a second workspace.rename over the user's manual rename.
    cx.run_until_parked();
    assert!(seen_cancelled.load(Ordering::Acquire));

    let first = peer.request();
    assert_eq!(first["method"], "workspace.rename");
    assert_eq!(first["params"]["label"], "Manual name");
    // Answer the first API request so the client's single-in-flight queue
    // transmits any follow-up request immediately.
    let first_id = first["id"].as_str().unwrap();
    peer.respond(
        &boot_id,
        first_id,
        &serde_json::json!({"id": first_id, "result": {}}),
    );

    // Queue a marker request to confirm no second workspace.rename followed.
    view.update(cx, |view, _| {
        view.endpoints[view.selected_endpoint]
            .connection
            .handle
            .as_ref()
            .unwrap()
            .request(
                &boot_id,
                sheprd_client::Method::WorkspaceRename,
                serde_json::json!({"workspace_id": "w1", "label": "Marker"}),
            )
            .unwrap();
    });
    let second = peer.request();
    assert_eq!(second["params"]["label"], "Marker");
}

#[gpui::test]
fn two_windows_watching_the_same_space_only_run_one_background_rename(cx: &mut TestAppContext) {
    let calls = Arc::new(AtomicUsize::new(0));
    let program = Program::new();
    let path = program.path.clone();

    let make = |cx: &mut TestAppContext, calls: Arc<AtomicUsize>| {
        let peer = MockPeer::advertising(&["workspace.rename"]);
        let handle = cx.add_window(|window, cx| {
            let mut view = fixture_window(window, cx);
            view.config.features.acp_chats = true;
            view.config.chat.auto_rename_spaces = true;
            peer.prepare(&mut view, cx);
            view.endpoints[0].connection.target = ConnectTarget::Local;
            view.live.local_daemon_peer = true;
            let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            snapshot.product_announcement = None;
            snapshot.config_diagnostic = None;
            snapshot.agents[0].tokens = vec![(sheprd_chat_protocol::TOKEN.into(), ENDPOINT.into())];
            view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(SpaceName::Name("Shared space name".into()))
            }));
            view
        });
        (handle, peer)
    };

    let (win1, mut peer1) = make(cx, calls.clone());
    let (win2, _peer2) = make(cx, calls.clone());

    let poll_handle = |handle: gpui::WindowHandle<SheprdWindow>, cx: &mut TestAppContext| {
        let p = path.clone();
        handle
            .update(cx, |view, window, cx| {
                view.poll_chats_with(
                    &mut |_, since, resend| {
                        crate::chat::link::Link::start(p.clone(), since, resend)
                    },
                    window,
                    cx,
                );
            })
            .unwrap();
    };

    poll_handle(win1, cx);
    let (mut stream1, _) = program.accept();
    send(&mut stream1, &welcome());
    send(&mut stream1, &snapshot(cursor(1, 0), vec![]));

    poll_handle(win2, cx);
    let (mut stream2, _) = program.accept();
    send(&mut stream2, &welcome());
    send(&mut stream2, &snapshot(cursor(1, 0), vec![]));

    wait_until(|| {
        poll_handle(win1, cx);
        poll_handle(win2, cx);
        win1.update(cx, |v, _, _| {
            v.chats.pane("w1:p1").is_some_and(|p| p.attached())
        })
        .unwrap()
            && win2
                .update(cx, |v, _, _| {
                    v.chats.pane("w1:p1").is_some_and(|p| p.attached())
                })
                .unwrap()
    });
    win1.update(cx, |v, _, cx| v.poll_auto_rename_spaces(cx))
        .unwrap();
    win2.update(cx, |v, _, cx| v.poll_auto_rename_spaces(cx))
        .unwrap();

    let entries = exchange(1, "one", "r1");
    send(&mut stream1, &snapshot(cursor(1, 1), entries.clone()));
    send(&mut stream2, &snapshot(cursor(1, 1), entries));
    wait_until(|| {
        poll_handle(win1, cx);
        poll_handle(win2, cx);
        win1.update(cx, |v, _, _| {
            v.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
        })
        .unwrap()
            && win2
                .update(cx, |v, _, _| {
                    v.chats.pane("w1:p1").unwrap().session.since() == Some(cursor(1, 1))
                })
                .unwrap()
    });

    // Both windows poll before either background job completes.
    win1.update(cx, |v, _, cx| v.poll_auto_rename_spaces(cx))
        .unwrap();
    // A third window connected to a different session on the same endpoint
    // (different boot_id) polling must not erase win1's active shared claim.
    let (win3, _peer3) = make(cx, calls.clone());
    win3.update(cx, |v, _, cx| {
        let snapshot = Arc::make_mut(v.live.snapshot.as_mut().unwrap());
        snapshot.boot_id = "other-session-boot".into();
        snapshot.workspaces.clear();
        v.poll_auto_rename_spaces(cx);
    })
    .unwrap();
    win2.update(cx, |v, _, cx| v.poll_auto_rename_spaces(cx))
        .unwrap();
    assert!(
        win1.update(cx, |v, _, _| v.auto_rename.is_running())
            .unwrap()
    );
    assert!(
        !win2
            .update(cx, |v, _, _| v.auto_rename.is_running())
            .unwrap()
    );

    cx.run_until_parked();
    // Polling win2 again after win1 finished must still not re-run.
    win2.update(cx, |v, _, cx| v.poll_auto_rename_spaces(cx))
        .unwrap();
    cx.run_until_parked();

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let request = peer1.request();
    assert_eq!(request["method"], "workspace.rename");
    assert_eq!(request["params"]["label"], "Shared space name");
}

#[gpui::test]
fn a_space_named_from_its_first_prompt_is_still_renamed_after_the_answer(cx: &mut TestAppContext) {
    use crate::browser::Store;
    use sheprd_backend::TerminalId;

    let (view, _peer, cx) = open_with_rename(cx);
    let program = Program::new();
    configure(&view, true, cx);

    let tid = TerminalId::new("t-prompt").unwrap();
    let (scope, space_id) =
        setup_kept_space_with_core_chat(&view, &tid, "fedcba9876543210fedcba9876543210", cx);
    // As `name_generated_core_spaces` names a new worktree from its prompt.
    cx.update(|_, cx| {
        Store::update(cx, |store| {
            store.rename_kept(&scope, &space_id, "Design API")
        });
        SheprdWindow::note_prompt_name(&scope, &space_id, "Design API", cx);
    });
    view.update(cx, |view, _| {
        view.auto_rename.set_runner_for_test(Arc::new(move |_, _| {
            Ok(SpaceName::Name("REST routes design".into()))
        }));
    });

    poll(&view, &program, cx);
    let (mut stream, _) = program.accept();
    send(&mut stream, &welcome());
    send(&mut stream, &snapshot(cursor(1, 0), vec![]));
    let key = core_pane::key(&tid);
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).is_some_and(|pane| pane.attached())
        })
    });
    send(
        &mut stream,
        &snapshot(cursor(1, 1), exchange(1, "Design API", "Drafted routes.")),
    );
    wait_until(|| {
        poll_all(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats.pane(&key).unwrap().session.since() == Some(cursor(1, 1))
        }) && !view.read_with(cx, |v, _| v.auto_rename.is_running())
    });

    let renamed = cx.update(|_, cx| {
        cx.global::<Store>()
            .kept_workspace(&scope, &space_id)
            .map(|w| w.label.clone())
    });
    assert_eq!(renamed.as_deref(), Some("REST routes design"));
}
