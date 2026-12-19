use super::*;
use crate::{attach::Downgrade, mirror::Mirror};
use sheprd_chat_protocol::{
    Author, EntryId, Guest, Image, REVISION, ToolContent, sha256_hex, thread::ThreadId,
};

const PNG_A: &str = "iVBORw0KGgo=";
const PNG_B: &str = "R0lGODlhAQABAAAAACw=";

fn kept_ready(dir: &std::path::Path, id: ThreadId) -> Harness {
    let mut cfg = config();
    cfg.cwd = kept::work();
    cfg.harness = Some(Agent::Claude);
    cfg.thread = Some(ThreadStart::read(dir.to_owned(), id).unwrap());
    let mut harness = harness_with(cfg);
    harness.session.start();
    let init = harness.sent()[0]["id"].as_i64().unwrap();
    harness.respond(init, json!({"protocolVersion": 1}));
    let open = harness.sent()[0]["id"].as_i64().unwrap();
    harness.respond(open, json!({"sessionId": "s1"}));
    harness
}

fn load_page(
    harness: &mut Harness,
    conn: ConnId,
    receiver: &Receiver<ServerMessage>,
    before: EntryId,
    limit: u32,
) -> (Vec<sheprd_chat_protocol::Entry>, bool, bool) {
    let id = CommandId::random();
    harness.session.handle(Input::Command {
        command: Command::LoadHistory { before, limit },
        conn,
        id,
    });
    let messages = drain(receiver);
    let page = messages.iter().find_map(|msg| match msg {
        ServerMessage::History {
            id: got,
            entries,
            has_more,
            trimmed,
        } if *got == id => Some((entries.clone(), *has_more, *trimmed)),
        _ => None,
    });
    assert!(
        messages
            .iter()
            .any(|msg| matches!(msg, ServerMessage::Ack { id: got, rejected: None } if *got == id))
    );
    page.expect("LoadHistory should return a History page")
}

fn load_media(
    harness: &mut Harness,
    conn: ConnId,
    receiver: &Receiver<ServerMessage>,
    media_id: &str,
) -> Option<Image> {
    let id = CommandId::random();
    harness.session.handle(Input::Command {
        command: Command::LoadMedia {
            id: media_id.to_owned(),
        },
        conn,
        id,
    });
    let messages = drain(receiver);
    assert!(
        messages
            .iter()
            .any(|msg| matches!(msg, ServerMessage::Ack { id: got, rejected: None } if *got == id))
    );
    messages
        .iter()
        .find_map(|msg| match msg {
            ServerMessage::Media {
                id: got,
                media_id: got_media,
                image,
            } if *got == id && got_media == media_id => Some(image.clone()),
            _ => None,
        })
        .expect("LoadMedia should return a ServerMessage::Media")
}

#[test]
fn initial_tail_slices_snapshot_and_load_history_bridges_memory_and_disk() {
    let dir = tempfile::tempdir().unwrap();
    let thread = ThreadId::random();
    let mut harness = kept_ready(dir.path(), thread);

    // Push a first prompt and enough large diffs so older entries spill to disk
    // while several recent entries remain in memory.
    let first = prompt(&mut harness, 0, "first prompt");
    for index in 0..24 {
        let call = format!("d{index}");
        let big = "x".repeat(128 * 1024);
        harness.update(json!({
            "sessionUpdate": "tool_call",
            "toolCallId": call,
            "title": format!("Edit file {index}"),
            "kind": "edit",
            "status": "completed",
            "content": [{"type": "diff", "path": format!("f{index}.rs"), "oldText": big, "newText": big}]
        }));
    }
    harness.respond(first, json!({"stopReason": "end_turn"}));

    let full_len = harness.transcript().entries.len();
    assert!(harness.transcript().truncated);
    assert!(full_len > 4);

    // Legacy client receives the entire in-memory transcript.
    let legacy_rx = harness.subscribe(1, false, None);
    let legacy_msgs = drain(&legacy_rx);
    let legacy_snapshot = legacy_msgs
        .iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(legacy_snapshot.entries.len(), full_len);

    // Slim client requests only the last 3 entries.
    let slim_rx = harness.subscribe_with(
        2,
        false,
        None,
        ClientCaps {
            initial_tail: 3,
            lazy_media: false,
        },
    );
    let slim_msgs = drain(&slim_rx);
    let slim_snapshot = slim_msgs
        .iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(transcript.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(slim_snapshot.entries.len(), 3);
    assert!(slim_snapshot.truncated);
    assert_eq!(
        slim_snapshot.entries,
        harness.transcript().entries[full_len - 3..]
    );

    // Page backwards seamlessly from in-memory entries into disk entries all
    // the way back to the first prompt without gaps or duplicates.
    let mut before = slim_snapshot.entries[0].id;
    let mut collected = slim_snapshot.entries;
    loop {
        let (page, has_more, trimmed) = load_page(&mut harness, ConnId(2), &slim_rx, before, 4);
        assert!(!trimmed);
        assert!(!page.is_empty());
        assert!(page.windows(2).all(|w| w[0].id < w[1].id));
        assert!(page.last().unwrap().id < before);
        before = page[0].id;
        let mut combined = page;
        combined.append(&mut collected);
        collected = combined;
        if !has_more {
            break;
        }
    }
    assert!(
        matches!(&collected[0].kind, EntryKind::User { text, .. } if text == "first prompt"),
        "paging should bridge memory and disk back to the first prompt"
    );
    // All entry IDs across the stitched conversation are strictly increasing.
    assert!(collected.windows(2).all(|w| w[0].id < w[1].id));
}

#[test]
fn initial_tail_on_unkept_session_pages_in_memory_entries_and_completes() {
    let mut harness = ready();
    let creator = sheprd_chat_protocol::EndpointId::random().chat_target();
    harness.session.transcript.creator = Some(creator.clone());
    for i in 0..8 {
        let id = prompt(&mut harness, 0, &format!("prompt {i}"));
        harness.agent_says(&format!("reply {i}"));
        harness.respond(id, json!({"stopReason": "end_turn"}));
    }
    let total = harness.transcript().entries.len();
    assert!(!harness.transcript().truncated);
    assert!(total >= 16);

    let rx = harness.subscribe_with(
        1,
        false,
        None,
        ClientCaps {
            initial_tail: 4,
            lazy_media: false,
        },
    );
    let snapshot = drain(&rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(snapshot.entries.len(), 4);
    assert!(snapshot.truncated);
    assert_eq!(snapshot.creator, Some(creator));

    let mut before = snapshot.entries[0].id;
    let mut collected = snapshot.entries;
    loop {
        let (page, has_more, trimmed) = load_page(&mut harness, ConnId(1), &rx, before, 5);
        assert!(!trimmed);
        assert!(!page.is_empty());
        assert!(page.last().unwrap().id < before);
        before = page[0].id;
        let mut combined = page;
        combined.append(&mut collected);
        collected = combined;
        if !has_more {
            break;
        }
    }
    assert_eq!(collected, harness.transcript().entries);
}

#[test]
fn slim_tail_replaces_out_of_window_mutations_with_cursor_noop() {
    let mut harness = ready();
    let turn = prompt(&mut harness, 0, "work");
    harness.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "early-call",
        "title": "Run step 1",
        "kind": "execute",
        "status": "in_progress"
    }));
    harness.agent_says("thinking");
    harness.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "late-call",
        "title": "Run step 2",
        "kind": "execute",
        "status": "completed"
    }));

    let rx = harness.subscribe_with(
        1,
        false,
        None,
        ClientCaps {
            initial_tail: 2,
            lazy_media: false,
        },
    );
    let mut client_transcript = drain(&rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(client_transcript.entries.len(), 2);

    // Updating the earlier tool call (which sits before the slim client's
    // tail window) must NOT fail `Transcript::apply` on the slim client.
    harness.update(json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "early-call",
        "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "done"}}]
    }));
    harness.respond(turn, json!({"stopReason": "end_turn"}));

    for msg in drain(&rx) {
        if let ServerMessage::Change { change, .. } = msg {
            client_transcript
                .apply(&change)
                .expect("slim client must stay in sync without UnknownEntry");
        }
    }
}

#[test]
fn lazy_media_strips_images_and_serves_load_media_while_legacy_gets_inline() {
    let mut harness = ready();
    let turn = prompt(&mut harness, 0, "show images");
    harness.update(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "data": PNG_A, "mimeType": "image/png"}
    }));
    harness.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "shot",
        "title": "Take screenshot",
        "kind": "execute",
        "status": "completed",
        "content": [{"type": "content", "content": {"type": "image", "data": PNG_B, "mimeType": "image/gif"}}]
    }));
    harness.respond(turn, json!({"stopReason": "end_turn"}));

    let expected_a = Image::new("image/png", PNG_A.to_owned())
        .unwrap()
        .content_meta()
        .unwrap();
    let expected_b = Image::new("image/gif", PNG_B.to_owned())
        .unwrap()
        .content_meta()
        .unwrap();

    // Legacy client gets full inline base64.
    let legacy_rx = harness.subscribe(1, false, None);
    let legacy_snap = drain(&legacy_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert!(legacy_snap.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Image { image, .. } if image.data == PNG_A && image.id.is_none()
    )));
    assert!(legacy_snap.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Tool(tool) if tool.content.iter().any(|c| matches!(
            c,
            ToolContent::Image { image } if image.data == PNG_B && image.id.is_none()
        ))
    )));

    // Lazy client receives stripped refs in snapshot.
    let lazy_rx = harness.subscribe_with(
        2,
        false,
        None,
        ClientCaps {
            initial_tail: 0,
            lazy_media: true,
        },
    );
    let lazy_snap = drain(&lazy_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert!(lazy_snap.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Image { image, .. }
            if image.is_lazy()
                && image.id.as_deref() == Some(expected_a.0.as_str())
                && image.byte_len == Some(expected_a.1)
    )));
    assert!(lazy_snap.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Tool(tool) if tool.content.iter().any(|c| matches!(
            c,
            ToolContent::Image { image }
                if image.is_lazy()
                    && image.id.as_deref() == Some(expected_b.0.as_str())
                    && image.byte_len == Some(expected_b.1)
        ))
    )));

    // An idle chat releases cached bytes. Its live entry locations still
    // serve both kinds of image to the same lazy client.
    assert!(harness.session.media.get(&expected_a.0).is_some());
    harness.session.configure_idle(0);
    let later = std::time::Instant::now() + std::time::Duration::from_secs(360);
    assert!(!harness.session.idle_at(later, |_, _| panic!()));
    assert!(harness.session.media.get(&expected_a.0).is_none());
    // Command::LoadMedia returns full bytes matching the content digest.
    let fetched_a = load_media(&mut harness, ConnId(2), &lazy_rx, &expected_a.0).unwrap();
    assert_eq!(fetched_a.data, PNG_A);
    assert_eq!(sha256_hex(&fetched_a.decode_bytes().unwrap()), expected_a.0);
    let fetched_b = load_media(&mut harness, ConnId(2), &lazy_rx, &expected_b.0).unwrap();
    assert_eq!(fetched_b.data, PNG_B);

    // Unknown valid hash and malformed path traversal ID return None safely.
    assert!(load_media(&mut harness, ConnId(2), &lazy_rx, &"0".repeat(64)).is_none());
    assert!(load_media(&mut harness, ConnId(2), &lazy_rx, "../etc/passwd").is_none());

    // Live streamed image change is stripped for lazy client, inline for legacy.
    let _ = drain(&legacy_rx);
    let _ = drain(&lazy_rx);
    let turn2 = prompt(&mut harness, 0, "another");
    harness.update(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "data": PNG_A, "mimeType": "image/png"}
    }));
    harness.respond(turn2, json!({"stopReason": "end_turn"}));
    assert!(drain(&legacy_rx).iter().any(|msg| matches!(
        msg,
        ServerMessage::Change {
            change: Change::Push { entry },
            ..
        } if matches!(&entry.kind, EntryKind::Image { image, .. } if image.data == PNG_A)
    )));
    assert!(drain(&lazy_rx).iter().any(|msg| matches!(
        msg,
        ServerMessage::Change {
            change: Change::Push { entry },
            ..
        } if matches!(&entry.kind, EntryKind::Image { image, .. } if image.is_lazy())
    )));

    // Guest connections cannot call LoadMedia.
    let guest_rx = harness.subscribe_with(
        3,
        false,
        None,
        ClientCaps {
            initial_tail: 0,
            lazy_media: true,
        },
    );
    let _ = drain(&guest_rx);
    let guest_prompt = CommandId::random();
    harness.session.handle(Input::Command {
        command: Command::GuestPrompt {
            guest: Guest::new("Alice", "cli"),
            text: "hi".into(),
        },
        conn: ConnId(3),
        id: guest_prompt,
    });
    let _ = drain(&guest_rx);
    let guest_media = CommandId::random();
    harness.session.handle(Input::Command {
        command: Command::LoadMedia {
            id: expected_a.0.clone(),
        },
        conn: ConnId(3),
        id: guest_media,
    });
    let guest_msgs = drain(&guest_rx);
    assert!(guest_msgs.iter().any(|msg| matches!(
        msg,
        ServerMessage::Ack {
            id,
            rejected: Some(Rejection::GuestOnly)
        } if *id == guest_media
    )));
    assert!(
        !guest_msgs
            .iter()
            .any(|m| matches!(m, ServerMessage::Media { .. }))
    );
}

#[test]
fn downgrade_blocks_server_media_for_non_lazy_clients() {
    let media = ServerMessage::Media {
        id: CommandId::random(),
        media_id: "a".repeat(64),
        image: Image::new("image/png", PNG_A.to_owned()),
    };
    let mut non_lazy = Downgrade::new(REVISION, false, false, false);
    assert!(non_lazy.message(media.clone()).is_none());

    let mut lazy = Downgrade::new(REVISION, false, false, false).with_lazy_media(true);
    assert_eq!(lazy.message(media.clone()), Some(media));
}

#[test]
fn mirror_supports_initial_tail_load_history_and_lazy_media() {
    let mut transcript = Transcript::new("Codex");
    transcript.read_only = true;
    let img = Image::new("image/png", PNG_A.to_owned()).unwrap();
    let (media_id, _) = img.content_meta().unwrap();
    transcript.entries = vec![
        sheprd_chat_protocol::Entry {
            id: EntryId(1),
            kind: EntryKind::Image {
                author: Author::Agent,
                image: img,
                caption: None,
            },
        },
        sheprd_chat_protocol::Entry {
            id: EntryId(2),
            kind: EntryKind::Agent {
                text: "second".into(),
            },
        },
        sheprd_chat_protocol::Entry {
            id: EntryId(3),
            kind: EntryKind::Agent {
                text: "third".into(),
            },
        },
    ];
    let mut mirror = Mirror::new(transcript, None);
    let (outbox, rx) = bounded(16);
    mirror.input(Input::Attach(Attach {
        caps: ClientCaps {
            initial_tail: 1,
            lazy_media: true,
        },
        conn: ConnId(1),
        delta: false,
        local: false,
        outbox,
        since: None,
    }));
    let msgs = drain(&rx);
    let snap = msgs
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(snap.entries.len(), 1);
    assert_eq!(snap.entries[0].id, EntryId(3));
    assert!(snap.truncated);

    // Load older history -> returns entries 1 and 2 with entry 1's image stripped.
    let hist_id = CommandId::random();
    mirror.input(Input::Command {
        command: Command::LoadHistory {
            before: EntryId(3),
            limit: 10,
        },
        conn: ConnId(1),
        id: hist_id,
    });
    let hist_msgs = drain(&rx);
    let hist_entries = hist_msgs
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::History {
                id,
                entries,
                has_more,
                ..
            } if id == hist_id => {
                assert!(!has_more);
                Some(entries)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(hist_entries.len(), 2);
    assert!(matches!(
        &hist_entries[0].kind,
        EntryKind::Image { image, .. } if image.is_lazy() && image.id.as_deref() == Some(media_id.as_str())
    ));

    // Fetch image bytes via LoadMedia on the mirror.
    let media_cmd = CommandId::random();
    mirror.input(Input::Command {
        command: Command::LoadMedia {
            id: media_id.clone(),
        },
        conn: ConnId(1),
        id: media_cmd,
    });
    let media_msgs = drain(&rx);
    assert!(media_msgs.iter().any(|m| matches!(
        m,
        ServerMessage::Media {
            id,
            media_id: got,
            image: Some(image),
        } if *id == media_cmd && *got == media_id && image.data == PNG_A
    )));
}

#[test]
fn delta_snapshot_strips_inline_images_for_lazy_clients_and_serves_load_media() {
    let mut harness = ready();
    let first_turn = prompt(&mut harness, 0, "before reconnect");
    harness.agent_says("hello");
    harness.respond(first_turn, json!({"stopReason": "end_turn"}));

    let lazy_caps = ClientCaps {
        initial_tail: 0,
        lazy_media: true,
    };
    let initial_rx = harness.subscribe_with_caps_and_delta(1, false, None, lazy_caps, true);
    let cursor = drain(&initial_rx)
        .into_iter()
        .find_map(|msg| match msg {
            ServerMessage::Snapshot { cursor, .. } => Some(cursor),
            _ => None,
        })
        .unwrap();
    harness.input(Input::Detach(ConnId(1)));

    // Push > CATCH_UP changes while disconnected, including both an agent
    // image entry and a tool image payload.
    let second_turn = prompt(&mut harness, 0, "busy turn with screenshots");
    for _ in 0..=CATCH_UP + 10 {
        harness.agent_says("x");
    }
    harness.update(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "data": PNG_A, "mimeType": "image/png"}
    }));
    harness.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "delta-shot",
        "title": "Screenshot during delta",
        "kind": "execute",
        "status": "completed",
        "content": [{"type": "content", "content": {"type": "image", "data": PNG_B, "mimeType": "image/gif"}}]
    }));
    harness.respond(second_turn, json!({"stopReason": "end_turn"}));
    assert!(harness.session.seq - cursor.seq > CATCH_UP);

    let expected_a = Image::new("image/png", PNG_A.to_owned())
        .unwrap()
        .content_meta()
        .unwrap();
    let expected_b = Image::new("image/gif", PNG_B.to_owned())
        .unwrap()
        .content_meta()
        .unwrap();

    // A revision 11+ lazy_media client receives a DeltaSnapshot with stripped refs.
    let lazy_rx = harness.subscribe_with_caps_and_delta(2, false, Some(cursor), lazy_caps, true);
    let messages = drain(&lazy_rx);
    let ServerMessage::DeltaSnapshot(delta) = &messages[1] else {
        panic!("expected DeltaSnapshot, got {:?}", messages[1]);
    };
    assert_eq!(delta.base_seq, cursor.seq);
    assert!(delta.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Image { image, .. }
            if image.is_lazy()
                && image.id.as_deref() == Some(expected_a.0.as_str())
                && image.byte_len == Some(expected_a.1)
    )));
    assert!(delta.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Tool(tool) if tool.content.iter().any(|c| matches!(
            c,
            ToolContent::Image { image }
                if image.is_lazy()
                    && image.id.as_deref() == Some(expected_b.0.as_str())
                    && image.byte_len == Some(expected_b.1)
        ))
    )));

    // Both stripped images are indexed and served cleanly via Command::LoadMedia.
    let fetched_a = load_media(&mut harness, ConnId(2), &lazy_rx, &expected_a.0).unwrap();
    assert_eq!(fetched_a.data, PNG_A);
    assert_eq!(sha256_hex(&fetched_a.decode_bytes().unwrap()), expected_a.0);
    let fetched_b = load_media(&mut harness, ConnId(2), &lazy_rx, &expected_b.0).unwrap();
    assert_eq!(fetched_b.data, PNG_B);
    assert_eq!(sha256_hex(&fetched_b.decode_bytes().unwrap()), expected_b.0);

    // A non-lazy revision 11+ client reconnecting from the same cursor gets inline base64.
    let inline_rx = harness.subscribe_with_delta(3, false, Some(cursor), true);
    let inline_msgs = drain(&inline_rx);
    let ServerMessage::DeltaSnapshot(inline_delta) = &inline_msgs[1] else {
        panic!("expected DeltaSnapshot, got {:?}", inline_msgs[1]);
    };
    assert!(inline_delta.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Image { image, .. } if image.data == PNG_A && image.id.is_none()
    )));
    assert!(inline_delta.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Tool(tool) if tool.content.iter().any(|c| matches!(
            c,
            ToolContent::Image { image } if image.data == PNG_B && image.id.is_none()
        ))
    )));
}

#[test]
fn same_epoch_reconnect_snapshot_refreshes_older_tool_cards_and_clears_floor() {
    let mut harness = ready();
    let turn = prompt(&mut harness, 0, "run build");
    harness.update(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "early-tool",
        "title": "Build project",
        "kind": "execute",
        "status": "in_progress"
    }));
    harness.agent_says("working");
    for i in 0..3 {
        harness.update(json!({
            "sessionUpdate": "tool_call",
            "toolCallId": format!("later-tool-{i}"),
            "title": format!("Later step {i}"),
            "kind": "execute",
            "status": "completed"
        }));
    }

    // Client attaches cold with a slim tail, then pages in the earlier tool card.
    let caps = ClientCaps {
        initial_tail: 2,
        lazy_media: false,
    };
    let first_rx = harness.subscribe_with(1, false, None, caps);
    let (cursor, initial_snap) = drain(&first_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { cursor, transcript } => Some((cursor, *transcript)),
            _ => None,
        })
        .unwrap();
    assert_eq!(initial_snap.entries.len(), 2);
    let (older, _, _) = load_page(
        &mut harness,
        ConnId(1),
        &first_rx,
        initial_snap.entries[0].id,
        10,
    );
    assert!(older.iter().any(|e| matches!(
        &e.kind,
        EntryKind::Tool(tool)
            if tool.call_id == "early-tool"
                && tool.status == sheprd_chat_protocol::ToolStatus::InProgress
    )));
    harness.input(Input::Detach(ConnId(1)));

    // While disconnected, the older tool card updates AND > CATCH_UP changes happen.
    harness.update(json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "early-tool",
        "status": "in_progress",
        "content": [{"type": "content", "content": {"type": "text", "text": "step 1 done"}}]
    }));
    for _ in 0..=CATCH_UP + 5 {
        harness.agent_says("x");
    }

    // Reconnect in the same epoch with `delta: false` so the server falls back
    // to `ServerMessage::Snapshot`. It must send the full in-memory transcript
    // (refreshing `early-tool`) and clear `floor` so later updates still arrive.
    let reconnected_rx = harness.subscribe_with_caps_and_delta(2, false, Some(cursor), caps, false);
    let reconnected_snap = drain(&reconnected_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        reconnected_snap.entries.len(),
        harness.transcript().entries.len(),
        "same-epoch fallback snapshot must refresh all live entries"
    );
    assert!(reconnected_snap.entries.iter().any(|e| matches!(
        &e.kind,
        EntryKind::Tool(tool)
            if tool.call_id == "early-tool"
                && tool.content.iter().any(|c| matches!(c, ToolContent::Text { text } if text == "step 1 done"))
    )));

    // Subsequent live completion of `early-tool` must be delivered as Replace,
    // not swallowed as a Change::Clients no-op.
    harness.update(json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "early-tool",
        "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "all green"}}]
    }));
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    let live_msgs = drain(&reconnected_rx);
    assert!(live_msgs.iter().any(|m| matches!(
        m,
        ServerMessage::Change {
            change: Change::Replace { entry },
            ..
        } if matches!(
            &entry.kind,
            EntryKind::Tool(tool)
                if tool.call_id == "early-tool"
                    && tool.status == sheprd_chat_protocol::ToolStatus::Completed
        )
    )));
}

#[test]
fn load_media_rejects_non_lazy_clients_enforces_rate_budget_and_skips_full_scan() {
    let mut harness = ready();
    let turn = prompt(&mut harness, 0, "show image");
    harness.update(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "image", "data": PNG_A, "mimeType": "image/png"}
    }));
    harness.respond(turn, json!({"stopReason": "end_turn"}));
    let (media_id, _) = Image::new("image/png", PNG_A.to_owned())
        .unwrap()
        .content_meta()
        .unwrap();

    // Non-lazy client (e.g. phone via remote-control or legacy client) is rejected
    // with Unsupported and receives no ServerMessage::Media.
    let legacy_rx = harness.subscribe(1, false, None);
    let _ = drain(&legacy_rx);
    let legacy_cmd = CommandId::random();
    harness.session.handle(Input::Command {
        command: Command::LoadMedia {
            id: media_id.clone(),
        },
        conn: ConnId(1),
        id: legacy_cmd,
    });
    let legacy_msgs = drain(&legacy_rx);
    assert!(legacy_msgs.iter().any(|m| matches!(
        m,
        ServerMessage::Ack {
            id,
            rejected: Some(Rejection::Unsupported)
        } if *id == legacy_cmd
    )));
    assert!(
        !legacy_msgs
            .iter()
            .any(|m| matches!(m, ServerMessage::Media { .. }))
    );

    // Lazy client that never received a stripped ref for an unstripped image
    // (or asks for a random unknown 64-hex id) gets None without scanning.
    let lazy_rx = harness.subscribe_with(
        2,
        false,
        None,
        ClientCaps {
            initial_tail: 0,
            lazy_media: true,
        },
    );
    let _ = drain(&lazy_rx);

    // Known stripped image resolves cleanly.
    assert_eq!(
        load_media(&mut harness, ConnId(2), &lazy_rx, &media_id)
            .unwrap()
            .data,
        PNG_A
    );

    // Flood beyond the per-connection sliding-window budget is rejected cleanly.
    let unknown = "f".repeat(64);
    let mut rejected_other = 0usize;
    for _ in 0..crate::session::media::MAX_LOAD_MEDIA_PER_WINDOW + 4 {
        let cmd = CommandId::random();
        harness.session.handle(Input::Command {
            command: Command::LoadMedia {
                id: unknown.clone(),
            },
            conn: ConnId(2),
            id: cmd,
        });
        let msgs = drain(&lazy_rx);
        if msgs.iter().any(|m| {
            matches!(
                m,
                ServerMessage::Ack {
                    id,
                    rejected: Some(Rejection::Other)
                } if *id == cmd
            )
        }) {
            assert!(
                !msgs
                    .iter()
                    .any(|m| matches!(m, ServerMessage::Media { .. }))
            );
            rejected_other += 1;
        }
    }
    assert!(
        rejected_other >= 4,
        "requests past MAX_LOAD_MEDIA_PER_WINDOW must be rejected"
    );
}

#[test]
fn mirror_same_epoch_reconnect_refreshes_entries_and_rejects_non_lazy_load_media() {
    let mut transcript = Transcript::new("Codex");
    transcript.read_only = true;
    let img = Image::new("image/png", PNG_A.to_owned()).unwrap();
    let (media_id, _) = img.content_meta().unwrap();
    transcript.entries = vec![
        sheprd_chat_protocol::Entry {
            id: EntryId(1),
            kind: EntryKind::Image {
                author: Author::Agent,
                image: img,
                caption: None,
            },
        },
        sheprd_chat_protocol::Entry {
            id: EntryId(2),
            kind: EntryKind::Agent {
                text: "second".into(),
            },
        },
        sheprd_chat_protocol::Entry {
            id: EntryId(3),
            kind: EntryKind::Agent {
                text: "third".into(),
            },
        },
    ];
    let mut mirror = Mirror::new(transcript, None);

    // Non-lazy client cannot invoke LoadMedia on a mirror.
    let (legacy_tx, legacy_rx) = bounded(16);
    mirror.input(Input::Attach(Attach {
        caps: ClientCaps {
            initial_tail: 1,
            lazy_media: false,
        },
        conn: ConnId(1),
        delta: false,
        local: false,
        outbox: legacy_tx,
        since: None,
    }));
    let initial_cursor = drain(&legacy_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { cursor, transcript } => {
                assert_eq!(transcript.entries.len(), 1);
                Some(cursor)
            }
            _ => None,
        })
        .unwrap();
    let cmd = CommandId::random();
    mirror.input(Input::Command {
        command: Command::LoadMedia { id: media_id },
        conn: ConnId(1),
        id: cmd,
    });
    let msgs = drain(&legacy_rx);
    assert!(msgs.iter().any(|m| matches!(
        m,
        ServerMessage::Ack {
            id,
            rejected: Some(Rejection::Unsupported)
        } if *id == cmd
    )));
    assert!(
        !msgs
            .iter()
            .any(|m| matches!(m, ServerMessage::Media { .. }))
    );

    // Same-epoch reconnect on the mirror receives the full in-memory transcript.
    let (reconn_tx, reconn_rx) = bounded(16);
    mirror.input(Input::Attach(Attach {
        caps: ClientCaps {
            initial_tail: 1,
            lazy_media: true,
        },
        conn: ConnId(2),
        delta: false,
        local: false,
        outbox: reconn_tx,
        since: Some(initial_cursor),
    }));
    let snap = drain(&reconn_rx)
        .into_iter()
        .find_map(|m| match m {
            ServerMessage::Snapshot { transcript, .. } => Some(*transcript),
            _ => None,
        })
        .unwrap();
    assert_eq!(snap.entries.len(), 3);
}
