//! A chat subscription against a real chat program: a cached transcript
//! resumes without a copy, anything else gets a snapshot, and a burst of
//! changes arrives gathered.

use super::*;
use sheprd_chat_protocol::{
    Change, ClientMessage as ChatClient, Cursor, EntryId, ServerMessage as ChatServer, Transcript,
    VERSION, read_frame, write_frame,
};
use std::{os::unix::net::UnixListener, sync::mpsc as std_mpsc};
use wire::View;

const BURST: u64 = 5;

/// [`BURST`] appends to the one agent entry.
fn appends() -> Vec<Change> {
    (0..BURST)
        .map(|_| Change::Append {
            id: EntryId(1),
            text: "b".into(),
        })
        .collect()
}

/// A chat program whose snapshot is at `cursor` with one agent entry; each
/// list on `burst` is sent back to back.
fn serve_chat(listener: UnixListener, cursor: Cursor, burst: std_mpsc::Receiver<Vec<Change>>) {
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        let _: Option<ChatClient> = read_frame(&mut reader).unwrap();
        let mut transcript = Transcript::new("Claude");
        transcript.entries = vec![sheprd_chat_protocol::Entry {
            id: EntryId(1),
            kind: sheprd_chat_protocol::EntryKind::Agent { text: "a".into() },
        }];
        let welcome = ChatServer::Welcome {
            agent: "Claude".into(),
            pane: Some("p1".into()),
            version: VERSION,
        };
        write_frame(&mut writer, &welcome).unwrap();
        let snapshot = ChatServer::Snapshot {
            cursor,
            transcript: Box::new(transcript),
        };
        write_frame(&mut writer, &snapshot).unwrap();
        let mut seq = cursor.seq;
        while let Ok(changes) = burst.recv() {
            for change in changes {
                seq += 1;
                let change = ChatServer::Change {
                    change,
                    cursor: Cursor {
                        epoch: cursor.epoch,
                        seq,
                    },
                };
                if write_frame(&mut writer, &change).is_err() {
                    return;
                }
            }
        }
    });
}

/// A session on a hub linked to the chat program, once the hub holds its
/// snapshot.
async fn linked(dir: &std::path::Path, cursor: Cursor) -> (Session, std_mpsc::Sender<Vec<Change>>) {
    let endpoint = EndpointId::random();
    let (burst, bursts) = std_mpsc::channel();
    let socket = sheprd_chat_protocol::endpoint_path(dir, &endpoint);
    serve_chat(UnixListener::bind(socket).unwrap(), cursor, bursts);
    let hub = Hub::offline_with_chats(layout(endpoint), dir.to_path_buf());
    tokio::time::timeout(Duration::from_secs(5), async {
        while hub.chat("p1").and_then(|chat| chat.base().1).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the chat never linked");
    let state = crate::web::tests::state_with(dir, hub);
    (Session::start(state), burst)
}

fn chat(since: Option<Cursor>) -> ClientMessage {
    ClientMessage::Subscribe {
        background: false,
        drafts: false,
        auth: false,
        changes: false,
        view: View::Chat { pane: "p1".into() },
        since,
        size: None,
    }
}

#[tokio::test]
async fn a_chat_followed_in_the_background_is_not_opened_until_a_screen_shows_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut session, _burst) = linked(dir.path(), Cursor::new_epoch()).await;
    let ClientMessage::Subscribe { view, size, .. } = chat(None) else {
        unreachable!()
    };
    let background = ClientMessage::Subscribe {
        background: true,
        drafts: false,
        auth: false,
        changes: false,
        view,
        since: None,
        size,
    };
    session.send(background).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatSnapshot(_)
    ));
    assert!(!session.state.opened.watched("p1"));

    // A screen opens it: the same view, now on screen, marks it opened.
    session.send(chat(None)).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatSnapshot(_)
    ));
    assert!(session.state.opened.watched("p1"));
}

#[tokio::test]
async fn a_cached_transcript_resumes_and_anything_else_gets_a_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = Cursor::new_epoch();
    let (mut session, _burst) = linked(dir.path(), Cursor { seq: 3, ..cursor }).await;
    let current = Cursor { seq: 3, ..cursor };

    session.send(chat(None)).await;
    let ServerMessage::ChatSnapshot(snapshot) = session.next().await else {
        panic!("not a snapshot");
    };
    assert_eq!(snapshot.cursor, Some(current));
    assert_eq!(snapshot.transcript.entries.len(), 1);

    session.send(chat(Some(current))).await;
    assert_eq!(
        session.next().await,
        ServerMessage::ChatResumed {
            pane: "p1".into(),
            cursor: current,
            connected: true,
        }
    );

    for stale in [Cursor { seq: 2, ..cursor }, Cursor::new_epoch()] {
        session.send(chat(Some(stale))).await;
        assert!(matches!(
            session.next().await,
            ServerMessage::ChatSnapshot(_)
        ));
    }
}

#[tokio::test]
async fn a_burst_of_changes_arrives_gathered_and_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = Cursor::new_epoch();
    let (mut session, burst) = linked(dir.path(), cursor).await;
    session.send(chat(Some(cursor))).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatResumed { .. }
    ));

    burst.send(appends()).unwrap();
    let mut seqs = Vec::new();
    let mut messages = 0;
    while seqs.len() < BURST as usize {
        let ServerMessage::ChatChanges { pane, changes } = session.next().await else {
            panic!("not changes");
        };
        assert_eq!(pane, "p1");
        messages += 1;
        seqs.extend(changes.iter().map(|step| step.cursor.seq));
    }
    assert_eq!(seqs, (1..=BURST).collect::<Vec<_>>());
    assert!(messages < BURST, "{messages} messages for {BURST} changes");
}

#[tokio::test]
async fn only_a_phone_that_reads_drafts_is_sent_them() {
    let dir = tempfile::tempdir().unwrap();
    let cursor = Cursor::new_epoch();
    let (mut session, burst) = linked(dir.path(), cursor).await;
    let reads = ClientMessage::Subscribe {
        background: false,
        drafts: true,
        auth: false,
        changes: false,
        view: View::Chat { pane: "p1".into() },
        since: Some(cursor),
        size: None,
    };
    let draft = Change::Draft {
        draft: sheprd_chat_protocol::Draft {
            text: "half a thought".into(),
            editor: sheprd_chat_protocol::EditorId::random(),
        },
    };
    session.send(reads).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatResumed { .. }
    ));
    burst.send(vec![draft.clone()]).unwrap();
    let ServerMessage::ChatChanges { changes, .. } = session.next().await else {
        panic!("not changes");
    };
    assert_eq!(changes[0].change, draft);

    // An app before drafts gets the client count at the same cursor.
    let current = changes[0].cursor;
    session.send(chat(Some(current))).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatResumed { .. }
    ));
    burst.send(vec![draft]).unwrap();
    let ServerMessage::ChatChanges { changes, .. } = session.next().await else {
        panic!("not changes");
    };
    assert_eq!(changes[0].cursor.seq, current.seq + 1);
    assert!(matches!(changes[0].change, Change::Clients { .. }));
}

#[tokio::test]
async fn draft_source_returns_only_the_epoch_and_rejects_a_reused_pane() {
    use crate::web::tests::{post, send, signed_in};
    use axum::http::header;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let cursor = Cursor::new_epoch();
    let (session, _burst) = linked(dir.path(), cursor).await;
    let (_, token) = signed_in(&session.state, 5);
    let authorized = |path: &str, body| {
        let mut req = post(path, body);
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        req
    };
    let request = authorized(
        "/api/v2/workspaces/w1/context",
        json!({"kind":"chat", "pane":"p1"}),
    );
    let (status, _, body) = send(&session.state, request).await;
    assert!(status.is_success(), "{body}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        json!({"epoch":cursor.epoch.to_string()})
    );

    let request = authorized(
        "/api/chat/p1/command?context_epoch=stale",
        json!({"command":"prompt", "text":"synthetic"}),
    );
    let (status, _, _) =
        tokio::time::timeout(Duration::from_secs(2), send(&session.state, request))
            .await
            .expect("a stale prompt must not reach the writer");
    assert!(!status.is_success());
}

#[tokio::test]
async fn inbox_updates_home_without_sending_unknown_changes_to_phone_transcripts() {
    use sheprd_chat_protocol::inbox::{Action, Edit, State as Inbox};
    let dir = tempfile::tempdir().unwrap();
    let cursor = Cursor::new_epoch();
    let (mut session, burst) = linked(dir.path(), cursor).await;
    session.send(chat(Some(cursor))).await;
    assert!(matches!(
        session.next().await,
        ServerMessage::ChatResumed { .. }
    ));
    let state = Inbox {
        revision: 1,
        settled: true,
        ..Default::default()
    };
    burst.send(vec![Change::Inbox { state }]).unwrap();
    let ServerMessage::ChatChanges { changes, .. } = session.next().await else {
        panic!("expected changes")
    };
    assert_eq!(changes[0].cursor.seq, cursor.seq + 1);
    assert!(matches!(changes[0].change, Change::Clients { .. }));
    let home = home(&session.state, &session.device);
    let row = &home.workspaces[0].chats[0];
    assert_eq!(row.summary.as_ref().unwrap().inbox, Some(state));
    let stale = Edit {
        action: Action::Wake,
        session: state.session,
        revision: 0,
        until_ms: None,
    };
    let result = edit_inbox(
        State(session.state.clone()),
        Device(session.device.clone()),
        Path(row.pane.clone()),
        Json(stale),
    )
    .await;
    assert!(matches!(result, Err(ApiError::Invalid(_))));
}
