use super::*;
use sheprd_chat_protocol::{Cursor, Entry, TurnSummary};
use std::sync::atomic::AtomicBool;

fn mock(end: TurnEnd, foreign: bool) -> Result<String> {
    let (client, mut server) = UnixStream::pair().unwrap();
    let peer = thread::spawn(move || {
        let Some(ClientMessage::Command {
            id,
            command:
                Command::BoundPrompt {
                    idle_only: true,
                    text,
                    ..
                },
        }) = read_frame(&mut server).unwrap()
        else {
            panic!("expected guarded prompt")
        };
        assert!(text.contains(&id.0.to_string()));
        let mut cursor = Cursor::new_epoch();
        let mut send = |change| {
            cursor.seq += 1;
            write_frame(&mut server, &ServerMessage::Change { cursor, change }).unwrap()
        };
        send(Change::Push {
            entry: Entry {
                id: EntryId(1),
                kind: EntryKind::User {
                    text: if foreign { "unrelated".into() } else { text },
                    files: 0,
                    note: None,
                    guest: None,
                },
            },
        });
        if foreign {
            return;
        }
        send(Change::Push {
            entry: Entry {
                id: EntryId(2),
                kind: EntryKind::Agent {
                    text: "progress".into(),
                },
            },
        });
        send(Change::Push {
            entry: Entry {
                id: EntryId(3),
                kind: EntryKind::Agent {
                    text: "final".into(),
                },
            },
        });
        send(Change::Append {
            id: EntryId(3),
            text: " reply".into(),
        });
        send(Change::Push {
            entry: Entry {
                id: EntryId(4),
                kind: EntryKind::Turn(TurnSummary {
                    end,
                    ended_ms: None,
                    duration_ms: 10,
                    tokens: None,
                    patch: Some("private patch".into()),
                }),
            },
        });
        if end == TurnEnd::Done {
            write_frame(&mut server, &ServerMessage::Ack { id, rejected: None }).unwrap()
        }
    });
    let result = send_over(
        client,
        &EndpointId::random(),
        "binding",
        "task",
        Until {
            deadline: Instant::now() + Duration::from_secs(2),
            stop: &AtomicBool::new(false),
        },
    );
    peer.join().unwrap();
    result
}

#[test]
fn graph_waits_for_matching_turn_and_ack() {
    assert_eq!(mock(TurnEnd::Done, false).unwrap(), "final reply");
    assert!(matches!(
        mock(TurnEnd::Done, true),
        Err(Error::UnconfirmedTask)
    ));
    for end in [
        TurnEnd::Failed,
        TurnEnd::Limit,
        TurnEnd::Refused,
        TurnEnd::Cancelled,
        TurnEnd::Other,
    ] {
        assert!(matches!(mock(end,false),Err(Error::TaskEnded(actual)) if actual==end));
    }
}

#[test]
fn graph_marks_overflow_after_an_exactly_full_chunk() {
    for chunk in ["a".repeat(4096), "🚀".repeat(1024)] {
        let mut value = String::new();
        append(&mut value, &chunk);
        append(&mut value, "");
        assert_eq!(value, chunk);
        append(&mut value, "later");
        let prefix = &chunk[..chunk.floor_char_boundary(4096 - '…'.len_utf8())];
        assert_eq!(value.trim_end(), format!("{prefix}…"));
        let clipped = value.clone();
        append(&mut value, "more");
        assert_eq!(value, clipped);
    }
}

#[test]
fn graph_handoff_is_bounded_at_unicode_boundaries() {
    let mut value = String::new();
    append(&mut value, &"🚀".repeat(1023));
    append(&mut value, "🚀🚀");
    append(&mut value, "secret");
    assert_eq!(value.len(), 4096);
    assert!(value.trim_end().ends_with('…'));
}

#[test]
fn graph_never_treats_ack_or_idle_as_success() {
    for rejected in [None, Some(Rejection::WatchBusy)] {
        let (client, mut server) = UnixStream::pair().unwrap();
        let peer = thread::spawn(move || {
            let Some(ClientMessage::Command { id, .. }) = read_frame(&mut server).unwrap() else {
                panic!("missing prompt")
            };
            let accepted = rejected.is_none();
            write_frame(&mut server, &ServerMessage::Ack { id, rejected }).unwrap();
            if accepted {
                write_frame(
                    &mut server,
                    &ServerMessage::Change {
                        cursor: Cursor::new_epoch(),
                        change: Change::Status {
                            status: Status::Idle,
                        },
                    },
                )
                .unwrap();
            }
        });
        let result = send_over(
            client,
            &EndpointId::random(),
            "binding",
            "task",
            Until {
                deadline: Instant::now() + Duration::from_secs(2),
                stop: &AtomicBool::new(false),
            },
        );
        peer.join().unwrap();
        assert!(matches!(
            result,
            Err(Error::UnconfirmedTask | Error::Rejected(Rejection::WatchBusy))
        ));
    }
}
