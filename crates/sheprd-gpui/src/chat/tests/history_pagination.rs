//! Paging older entries from the chat's kept on-disk thread: session state
//! transitions, clicking the top button, auto-loading near the top, preserving
//! loaded history across live truncation and same-epoch snapshots, and updating
//! the turn ruler and changed-files rail.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::chat::session::{HistoryState, Session};
use gpui::{ListOffset, Modifiers, TestAppContext, px};
use sheprd_chat_protocol::{Command, Rejection, Tool, ToolContent, ToolKind, ToolStatus};
use sheprd_client::ConnectTarget;

fn user(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            guest: None,
            files: 0,
            note: None,
            text: text.into(),
        },
    }
}

fn edit(id: u64, path: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Tool(Tool {
            call_id: format!("edit-{id}"),
            content: vec![ToolContent::Diff {
                new: "after\n".into(),
                old: Some("before\n".into()),
                path: path.into(),
            }],
            kind: ToolKind::Edit,
            locations: vec![path.into()],
            parent: None,
            started_ms: None,
            status: ToolStatus::Completed,
            title: format!("Edit {path}"),
        }),
    }
}

fn truncated_snapshot(at: Cursor, entries: Vec<Entry>) -> ServerMessage {
    let ServerMessage::Snapshot {
        cursor,
        mut transcript,
    } = snapshot(at, entries)
    else {
        unreachable!("snapshot");
    };
    transcript.truncated = true;
    ServerMessage::Snapshot { cursor, transcript }
}

fn live_truncated(at: Cursor, entries: Vec<Entry>) -> Session {
    let mut session = Session::default();
    session.begin();
    session.receive(welcome()).unwrap();
    session.receive(truncated_snapshot(at, entries)).unwrap();
    session
}

/// The next message, past the outline a truncated chat asks for first.
fn read_past_outline(stream: &mut Peer) -> Option<ClientMessage> {
    match read(stream) {
        Some(ClientMessage::Command {
            command: Command::LoadOutline { .. },
            ..
        }) => read(stream),
        message => message,
    }
}

#[test]
fn session_pages_older_entries_and_preserves_them_across_live_truncation_and_reconnect() {
    let mut session = live_truncated(cursor(1, 5), vec![user(10, "Commit"), agent(11, "Pushed")]);
    assert_eq!(session.history_state(), HistoryState::Available);

    // Request page 1.
    let ClientMessage::Command {
        command: Command::LoadHistory { before, limit },
        id: req1,
    } = session.request_history(50).unwrap()
    else {
        panic!("expected LoadHistory");
    };
    assert_eq!(before, EntryId(10));
    assert_eq!(limit, 50);
    assert_eq!(session.history_state(), HistoryState::Loading(req1));
    assert!(session.request_history(50).is_none());

    // Receive page 1 with more available.
    assert!(
        session
            .receive(ServerMessage::History {
                id: req1,
                entries: vec![user(5, "Implement feature"), agent(6, "Done")],
                has_more: true,
                trimmed: false,
            })
            .unwrap()
    );
    assert_eq!(session.history_state(), HistoryState::Available);
    assert_eq!(
        session
            .transcript()
            .entries
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![EntryId(5), EntryId(6), EntryId(10), EntryId(11)]
    );

    // Live truncation from the server does not evict already-loaded history.
    session
        .receive(change(
            Change::Truncate {
                before: EntryId(11),
            },
            cursor(1, 6),
        ))
        .unwrap();
    assert_eq!(
        session
            .transcript()
            .entries
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![EntryId(5), EntryId(6), EntryId(10), EntryId(11)]
    );

    // Same-epoch reconnect snapshot preserves the contiguous loaded prefix.
    session
        .receive(truncated_snapshot(
            cursor(1, 9),
            vec![agent(11, "Pushed"), agent(12, "Checks passed")],
        ))
        .unwrap();
    assert_eq!(
        session
            .transcript()
            .entries
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![
            EntryId(5),
            EntryId(6),
            EntryId(10),
            EntryId(11),
            EntryId(12)
        ]
    );
    assert_eq!(session.history_state(), HistoryState::Available);

    // Request page 2 and reach the trimmed boundary.
    let ClientMessage::Command {
        command: Command::LoadHistory { before, .. },
        id: req2,
    } = session.request_history(50).unwrap()
    else {
        panic!("expected LoadHistory");
    };
    assert_eq!(before, EntryId(5));
    session
        .receive(ServerMessage::History {
            id: req2,
            entries: vec![user(1, "First prompt")],
            has_more: false,
            trimmed: true,
        })
        .unwrap();
    assert_eq!(session.history_state(), HistoryState::Trimmed);
    assert_eq!(session.transcript().entries[0].id, EntryId(1));
}

#[test]
fn older_server_rejection_falls_back_to_trimmed_without_error_toast_and_disconnect_retries() {
    let mut session = live_truncated(cursor(1, 0), vec![agent(10, "tail")]);
    let ClientMessage::Command { id, .. } = session.request_history(50).unwrap() else {
        panic!("expected LoadHistory");
    };
    // Dropping connection while loading resets to Available for retry.
    session.lost(&Error::Closed);
    assert_eq!(session.history_state(), HistoryState::Available);
    session.begin();
    session.receive(welcome()).unwrap();
    let ClientMessage::Command { id: retry, .. } = session.request_history(50).unwrap() else {
        panic!("expected LoadHistory");
    };
    assert_ne!(id, retry);

    // Older server replies Unsupported -> transitions quietly to Trimmed.
    assert!(
        session
            .receive(ServerMessage::Ack {
                id: retry,
                rejected: Some(Rejection::Unsupported),
            })
            .unwrap()
    );
    assert_eq!(session.history_state(), HistoryState::Trimmed);
    assert_eq!(session.rejection(), None);
}

#[test]
fn live_truncation_during_first_history_load_leaves_no_gap() {
    let mut session = live_truncated(
        cursor(1, 5),
        vec![user(10, "Turn 2"), agent(15, "Middle"), agent(20, "Tail")],
    );
    let ClientMessage::Command {
        command: Command::LoadHistory { before, .. },
        id,
    } = session.request_history(50).unwrap()
    else {
        panic!("expected LoadHistory");
    };
    assert_eq!(before, EntryId(10));
    assert_eq!(session.history_state(), HistoryState::Loading(id));

    // Live truncation arrives before the first History response lands.
    session
        .receive(change(
            Change::Truncate {
                before: EntryId(20),
            },
            cursor(1, 6),
        ))
        .unwrap();
    // Entries 10 and 15 must stay intact so the returning page (< 10) joins seamlessly.
    assert_eq!(
        session
            .transcript()
            .entries
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![EntryId(10), EntryId(15), EntryId(20)]
    );

    session
        .receive(ServerMessage::History {
            id,
            entries: vec![user(1, "Turn 1"), agent(5, "Reply 1")],
            has_more: false,
            trimmed: false,
        })
        .unwrap();
    assert_eq!(
        session
            .transcript()
            .entries
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![
            EntryId(1),
            EntryId(5),
            EntryId(10),
            EntryId(15),
            EntryId(20)
        ]
    );
    assert_eq!(session.history_state(), HistoryState::Complete);
}

#[gpui::test]
fn clicking_load_earlier_pages_entries_and_updates_turns_and_changed_files(
    cx: &mut TestAppContext,
) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(
        &view,
        &program,
        truncated_snapshot(
            cursor(1, 0),
            vec![
                edit(110, "src/new.rs"),
                user(111, "Commit and push"),
                agent(112, "Committed."),
            ],
        ),
        cx,
    );

    let button = cx.debug_bounds("chat-history-load").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-history-loading").is_some());

    let Some(ClientMessage::Command {
        id,
        command: Command::LoadHistory { before, .. },
    }) = read_past_outline(&mut stream)
    else {
        panic!("expected LoadHistory command");
    };
    assert_eq!(before, EntryId(110));

    // A whole page of steps does not satisfy the click. Keep going even
    // outside the automatic 24-row scrolling runway.
    send(
        &mut stream,
        &ServerMessage::History {
            id,
            entries: (10..110).map(|n| agent(n, "Working")).collect(),
            has_more: true,
            trimmed: false,
        },
    );
    send(&mut stream, &ServerMessage::Ack { id, rejected: None });
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            let pane = view.chats.pane("w1:p1").unwrap();
            matches!(pane.session.history_state(), HistoryState::Loading(next) if next != id)
        })
    });
    let Some(ClientMessage::Command {
        id,
        command: Command::LoadHistory { before, .. },
    }) = read_past_outline(&mut stream)
    else {
        panic!("expected another page without a second click");
    };
    assert_eq!(before, EntryId(10));

    send(
        &mut stream,
        &ServerMessage::History {
            id,
            entries: vec![
                user(1, "Build automations"),
                edit(2, "src/earlier.rs"),
                agent(3, "Built automations."),
            ],
            has_more: false,
            trimmed: false,
        },
    );
    send(&mut stream, &ServerMessage::Ack { id, rejected: None });
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats
                .pane("w1:p1")
                .is_some_and(|pane| pane.session.history_state() == HistoryState::Complete)
        })
    });

    assert!(cx.debug_bounds("chat-history-load").is_none());
    assert!(cx.debug_bounds("chat-history-loading").is_none());
    assert!(cx.debug_bounds("chat-history-trimmed").is_none());

    let (turns, changed_paths): (Vec<String>, Vec<String>) = view.read_with(cx, |view, _| {
        let pane = view.chats.pane("w1:p1").unwrap();
        let turns =
            crate::chat::turns::turns(std::iter::empty(), &pane.session.transcript().entries, None)
                .0
                .into_iter()
                .map(|turn| turn.label)
                .collect();
        let changed = pane
            .prepared
            .changed()
            .iter()
            .map(|diff| diff.path.clone())
            .collect();
        (turns, changed)
    });
    assert_eq!(turns, vec!["Build automations", "Commit and push"]);
    assert!(changed_paths.contains(&"src/earlier.rs".to_owned()));
    assert!(changed_paths.contains(&"src/new.rs".to_owned()));
}

#[gpui::test]
fn scrolling_near_top_auto_loads_earlier_history(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let entries: Vec<Entry> = (20..60).map(|id| agent(id, &format!("msg {id}"))).collect();
    let mut stream = attach_with(
        &view,
        &program,
        truncated_snapshot(cursor(1, 0), entries),
        cx,
    );

    // While following at the bottom, nothing auto-loads yet.
    poll(&view, &program, cx);
    let loading = view.read_with(cx, |view, _| {
        view.chats.pane("w1:p1").unwrap().session.history_state()
    });
    assert_eq!(loading, HistoryState::Available);

    // Scrolling up within the prefetch runway triggers automatic paging.
    view.update(cx, |view, cx| {
        let pane = view.chats.pane_mut("w1:p1").unwrap();
        pane.glide.user_scrolled();
        pane.list.scroll_to(ListOffset {
            item_ix: 12,
            offset_in_item: px(0.),
        });
        cx.notify();
    });
    poll(&view, &program, cx);

    let Some(ClientMessage::Command {
        id,
        command: Command::LoadHistory { before, .. },
    }) = read_past_outline(&mut stream)
    else {
        panic!("expected automatic LoadHistory command");
    };
    assert_eq!(before, EntryId(20));

    send(
        &mut stream,
        &ServerMessage::History {
            id,
            entries: vec![user(1, "Original prompt"), agent(2, "First reply")],
            has_more: false,
            trimmed: true,
        },
    );
    send(&mut stream, &ServerMessage::Ack { id, rejected: None });
    wait_until(|| {
        poll(&view, &program, cx);
        view.read_with(cx, |view, _| {
            view.chats
                .pane("w1:p1")
                .is_some_and(|pane| pane.session.history_state() == HistoryState::Trimmed)
        })
    });

    let (count, top_ix, state) = view.read_with(cx, |view, _| {
        let pane = view.chats.pane("w1:p1").unwrap();
        (
            pane.session.transcript().entries.len(),
            pane.list.logical_scroll_top().item_ix,
            pane.session.history_state(),
        )
    });
    assert_eq!(count, 42);
    // Viewport stayed anchored on the entry that used to be at index 12.
    assert_eq!(top_ix, 14);
    assert_eq!(state, HistoryState::Trimmed);
}
