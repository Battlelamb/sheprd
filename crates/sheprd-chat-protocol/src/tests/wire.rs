use serde_json::json;

use super::*;

#[test]
fn messages_use_stable_tagged_json() {
    let hello = ClientMessage::Hello {
        client: ClientKind::Gui,
        revision: REVISION,
        since: None,
        version: VERSION,
        drafts: false,
        auth: false,
        initial_tail: 0,
        lazy_media: false,
        viewed: false,
    };
    assert_eq!(
        serde_json::to_value(&hello).unwrap(),
        json!({
            "type": "hello", "client": "gui", "revision": REVISION, "since": null,
            "version": VERSION,
        })
    );
    let answer = Command::Answer {
        option: "allow".to_owned(),
        permission: PermissionId(4),
    };
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        json!({"command": "answer", "option": "allow", "permission": 4})
    );
}

#[test]
fn unknown_enum_values_from_a_newer_peer_fall_back() {
    let kind: ToolKind = serde_json::from_value(json!("teleport")).unwrap();
    assert_eq!(kind, ToolKind::Other);
    let kind: PermissionKind = serde_json::from_value(json!("ask_later")).unwrap();
    assert_eq!(kind, PermissionKind::Other);
    let rejection: Rejection = serde_json::from_value(json!("rate_limited")).unwrap();
    assert_eq!(rejection, Rejection::Other);
    let client: ClientKind = serde_json::from_value(json!("phone")).unwrap();
    assert_eq!(client, ClientKind::Other);
}

#[test]
fn transcripts_without_newer_fields_still_decode() {
    let transcript: Transcript = serde_json::from_value(json!({"agent": "Claude"})).unwrap();
    assert_eq!(transcript, Transcript::new("Claude"));
}

#[test]
fn a_snapshot_round_trips_every_entry_kind() {
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![
        user(1, "fix it"),
        Entry {
            id: EntryId(2),
            kind: EntryKind::Thought {
                text: "hmm".to_owned(),
            },
        },
        tool(3, ToolStatus::InProgress),
        Entry {
            id: EntryId(4),
            kind: EntryKind::Tool(Tool {
                call_id: "c2".to_owned(),
                content: vec![
                    ToolContent::Diff {
                        new: "b".to_owned(),
                        old: Some("a".to_owned()),
                        path: "/x".to_owned(),
                    },
                    ToolContent::Text {
                        text: "ok".to_owned(),
                    },
                    ToolContent::Terminal {
                        id: "t1".to_owned(),
                    },
                ],
                kind: ToolKind::Edit,
                locations: vec!["/x".to_owned()],
                parent: None,
                started_ms: None,
                status: ToolStatus::Completed,
                title: "Edit x".to_owned(),
            }),
        },
        agent(5, "done"),
        Entry {
            id: EntryId(6),
            kind: EntryKind::Notice {
                answers: Vec::new(),
                details: None,
                level: NoticeLevel::Warning,
                text: "cancelled".to_owned(),
            },
        },
    ];
    transcript.permissions = vec![permission(1)];
    transcript.status = Status::Failed {
        message: "boom".to_owned(),
        restarts: false,
    };
    let message = ServerMessage::Snapshot {
        cursor: Cursor {
            epoch: uuid::Uuid::new_v4(),
            seq: 9,
        },
        transcript: Box::new(transcript),
    };
    let bytes = encode_frame(&message).unwrap();
    assert_eq!(
        read_frame::<_, ServerMessage>(&mut bytes.as_slice()).unwrap(),
        Some(message)
    );
}

#[test]
fn a_tool_start_is_optional_either_way() {
    let older = json!({"call_id": "c", "title": "ls"});
    let tool: Tool = serde_json::from_value(older).unwrap();
    assert_eq!(tool.started_ms, None);
    let sent = serde_json::to_value(&tool).unwrap();
    assert!(
        sent.get("started_ms").is_none(),
        "older peers see no new key"
    );
    let tool = Tool {
        started_ms: Some(5),
        ..tool
    };
    let sent = serde_json::to_value(&tool).unwrap();
    assert_eq!(serde_json::from_value::<Tool>(sent).unwrap(), tool);
}

#[test]
fn load_history_command_and_history_page_round_trip() {
    let id = CommandId::random();
    let request = ClientMessage::Command {
        command: Command::LoadHistory {
            before: EntryId(42),
            limit: 100,
        },
        id,
    };
    let encoded = encode_frame(&request).unwrap();
    assert_eq!(
        read_frame::<_, ClientMessage>(&mut encoded.as_slice()).unwrap(),
        Some(request)
    );

    let default_limit: Command =
        serde_json::from_value(json!({"command": "load_history", "before": 7})).unwrap();
    assert_eq!(
        default_limit,
        Command::LoadHistory {
            before: EntryId(7),
            limit: 0,
        }
    );

    let reply = ServerMessage::History {
        id,
        entries: vec![user(1, "hello"), agent(2, "world")],
        has_more: true,
        trimmed: false,
    };
    let value = serde_json::to_value(&reply).unwrap();
    assert!(value.get("trimmed").is_none());
    let encoded = encode_frame(&reply).unwrap();
    assert_eq!(
        read_frame::<_, ServerMessage>(&mut encoded.as_slice()).unwrap(),
        Some(reply)
    );
}

#[test]
fn a_snapshot_keeps_the_restored_entries_of_a_resumed_session() {
    // JSON writes the map's keys as text. Inside the tagged message serde
    // buffers the frame, and before the fix it rejected the key "1".
    let mut transcript = Transcript::new("Claude");
    transcript.session = Some(SessionInfo {
        restored_entries: [(EntryId(1), EntryId(7)), (EntryId(195), EntryId(9))]
            .into_iter()
            .collect(),
        can_steer: false,
        continued: None,
        cwd: None,
        id: "s".to_owned(),
        title: None,
    });
    let message = ServerMessage::Snapshot {
        cursor: Cursor {
            epoch: uuid::Uuid::new_v4(),
            seq: 1,
        },
        transcript: Box::new(transcript),
    };
    let bytes = encode_frame(&message).unwrap();
    assert!(
        String::from_utf8_lossy(&bytes).contains(r#""restored_entries":{"1":7,"195":9}"#),
        "the wire format stays the same"
    );
    assert_eq!(
        read_frame::<_, ServerMessage>(&mut bytes.as_slice()).unwrap(),
        Some(message)
    );
}

#[test]
fn restored_entry_keys_must_be_the_digits_of_an_id() {
    let snapshot = |keys: &str| {
        let mut transcript = serde_json::to_value(Transcript::new("Claude")).unwrap();
        transcript["session"] =
            serde_json::from_str(&format!(r#"{{"id":"s","restored_entries":{{{keys}}}}}"#))
                .unwrap();
        let message = json!({
            "type": "snapshot",
            "cursor": {"epoch": uuid::Uuid::nil(), "seq": 1},
            "transcript": transcript,
        });
        serde_json::from_value::<ServerMessage>(message)
    };
    let restored = |message: ServerMessage| match message {
        ServerMessage::Snapshot { transcript, .. } => transcript.session.unwrap().restored_entries,
        other => panic!("not a snapshot: {other:?}"),
    };
    let map = restored(snapshot(r#""0":1,"18446744073709551615":2"#).unwrap());
    assert_eq!(map.get(&EntryId(0)), Some(&EntryId(1)));
    assert_eq!(map.get(&EntryId(u64::MAX)), Some(&EntryId(2)));
    for keys in [
        r#""1":7,"01":9"#,
        r#""+1":9"#,
        r#""-1":9"#,
        r#""":9"#,
        r#"" 1":9"#,
        r#""18446744073709551616":9"#,
    ] {
        assert!(snapshot(keys).is_err(), "accepted {keys}");
    }
}
