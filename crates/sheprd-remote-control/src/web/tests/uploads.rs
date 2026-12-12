use super::*;
use crate::web::uploads::{Error, MAX_UPLOAD, sniff};
use sheprd_chat_protocol::{Attachment, ImageType};

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

#[test]
fn pictures_are_known_by_their_bytes_not_their_name() {
    assert_eq!(sniff(PNG), Some(ImageType::Png));
    assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), Some(ImageType::Jpeg));
    assert_eq!(sniff(b"GIF89a.."), Some(ImageType::Gif));
    assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageType::Webp));
    assert_eq!(sniff(b"#!/bin/sh\nrm -rf /"), None);
    assert_eq!(sniff(b""), None);
}

#[test]
fn an_upload_is_attached_by_id_and_stored_privately() {
    let dir = tempfile::tempdir().unwrap();
    let uploads = Uploads::new(dir.path());
    let id = uploads.store("abc123".into(), PNG, 1_000).unwrap();
    let resolved = uploads.resolve(&[Attachment { path: id }], 1_000).unwrap();
    let path = std::path::Path::new(&resolved[0].path);
    assert!(path.starts_with(dir.path().join("uploads")));
    assert_eq!(std::fs::read(path).unwrap(), PNG);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn a_phone_cannot_attach_a_path_or_a_non_picture() {
    let dir = tempfile::tempdir().unwrap();
    let uploads = Uploads::new(dir.path());
    assert!(matches!(
        uploads.resolve(
            &[Attachment {
                path: "/etc/passwd".into()
            }],
            0
        ),
        Err(Error::UnknownUpload)
    ));
    assert!(matches!(
        uploads.store("x".into(), b"not a picture", 0),
        Err(Error::NotAnImage)
    ));
    let mut huge = PNG.to_vec();
    huge.resize(MAX_UPLOAD + 1, 0);
    assert!(matches!(
        uploads.store("y".into(), &huge, 0),
        Err(Error::TooLarge)
    ));
}

#[test]
fn uploads_expire_after_a_day() {
    let dir = tempfile::tempdir().unwrap();
    let uploads = Uploads::new(dir.path());
    let day = 24 * 60 * 60 * 1000;
    let id = uploads.store("old".into(), PNG, 0).unwrap();
    let attachment = [Attachment { path: id }];
    let path = uploads.resolve(&attachment, day - 1).unwrap()[0]
        .path
        .clone();
    // Past its lifetime it cannot be attached, even before a sweep.
    assert!(matches!(
        uploads.resolve(&attachment, day),
        Err(Error::UnknownUpload)
    ));
    uploads.prune(day);
    assert!(!std::path::Path::new(&path).exists());
}

#[test]
fn pictures_from_an_earlier_run_are_deleted_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let earlier = Uploads::new(dir.path());
    let id = earlier.store("left".into(), PNG, 0).unwrap();
    let path = earlier.resolve(&[Attachment { path: id }], 0).unwrap()[0]
        .path
        .clone();
    let restarted = Uploads::new(dir.path());
    restarted.remove_leftovers();
    assert!(!std::path::Path::new(&path).exists());
    // A missing folder is fine.
    Uploads::new(&dir.path().join("none")).remove_leftovers();
}

#[tokio::test]
async fn uploading_to_an_unknown_chat_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let request = HttpRequest::post("/api/chat/p9/upload")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(PNG))
        .unwrap();
    // No session: refused before anything is stored.
    assert_eq!(send(&state, request).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn mobile_edit_cannot_name_a_local_path_or_upload_to_a_missing_question() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, token) = signed_in(&state, 1);
    let id = uuid::Uuid::new_v4();
    for action in [
        serde_json::json!({"command":"answer_with_file","permission":4,"file_token":id,"text":"",
            "attachment":{"path":"/unrelated.txt"}}),
        serde_json::json!({"command":"edit_queued","id":id,"edit_token":id,"keep":[],"text":"draft",
            "attachments":[{"path":"/unrelated.png"}]}),
    ] {
        let mut request = post("/api/chat/p1/command", action);
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        assert_eq!(send(&state, request).await.0, StatusCode::BAD_REQUEST);
    }
    let request = HttpRequest::post(format!(
        "/api/chat/p1/questions/4/{id}/file?name=survey.csv"
    ))
    .header(header::AUTHORIZATION, format!("Bearer {token}"))
    .header(header::CONTENT_TYPE, "application/octet-stream")
    .body(Body::from("x,y"))
    .unwrap();
    assert_eq!(send(&state, request).await.0, StatusCode::NOT_FOUND);
}

#[cfg(unix)]
#[tokio::test]
async fn mobile_edit_only_an_explicit_scoped_answer_reaches_the_chat() {
    use sheprd_chat_protocol::{
        ClientMessage, Command, CommandId, Cursor, Permission, PermissionId, Question,
        ServerMessage, Status, Transcript, VERSION, endpoint_path, read_frame, write_frame,
    };
    use sheprd_client::protocol::AgentStatus;
    use std::{os::unix::net::UnixListener, time::Duration};

    let dir = tempfile::tempdir().unwrap();
    let row = attention::chat("p1", AgentStatus::Working);
    let listener = UnixListener::bind(endpoint_path(dir.path(), &row.endpoint)).unwrap();
    let token = CommandId::random();
    let (finish, wait) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        let mut reader = std::io::BufReader::new(socket.try_clone().unwrap());
        let _: Option<ClientMessage> = read_frame(&mut reader).unwrap();
        let mut transcript = Transcript::new("Claude");
        transcript.status = Status::Working;
        transcript.permissions.push(Permission {
            id: PermissionId(4),
            title: "Which map?".into(),
            options: vec![],
            guest: None,
            call_id: None,
            question: Some(Question {
                file_token: Some(token),
                ..Question::default()
            }),
        });
        write_frame(
            &mut socket,
            &ServerMessage::Welcome {
                agent: "Claude".into(),
                pane: Some("p1".into()),
                version: VERSION,
            },
        )
        .unwrap();
        write_frame(
            &mut socket,
            &ServerMessage::Snapshot {
                cursor: Cursor {
                    epoch: uuid::Uuid::new_v4(),
                    seq: 0,
                },
                transcript: Box::new(transcript),
            },
        )
        .unwrap();
        let Some(ClientMessage::Command { id, command }) = read_frame(&mut reader).unwrap() else {
            panic!("expected an answer");
        };
        write_frame(&mut socket, &ServerMessage::Ack { id, rejected: None }).unwrap();
        let _ = wait.recv_timeout(Duration::from_secs(8));
        command
    });
    let mut layout = attention::layout(vec![row], vec![]);
    layout.connected = true;
    let state = state_with(
        dir.path(),
        Hub::offline_with_chats(layout, dir.path().to_owned()),
    );
    let (_, owner) = signed_in(&state, 1);
    let (_, other) = signed_in(&state, 2);
    assert!(state.hub.chat_ready("p1", Duration::from_secs(5)).await);
    let upload = HttpRequest::post(format!(
        "/api/chat/p1/questions/4/{}/file?name=map.csv",
        token.0
    ))
    .header(header::AUTHORIZATION, format!("Bearer {owner}"))
    .header(header::CONTENT_TYPE, "application/octet-stream")
    .body(Body::from("x,y"))
    .unwrap();
    let (status, _, body) = send(&state, upload).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let handle = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"].clone();
    for (bearer, expected) in [(other, StatusCode::BAD_REQUEST), (owner, StatusCode::OK)] {
        let mut request = post(
            "/api/chat/p1/command",
            json!({
                "command": "answer_with_file", "permission": 4, "file_token": token,
                "text": "Use this one", "attachment": { "path": handle },
            }),
        );
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {bearer}").parse().unwrap(),
        );
        let (status, _, body) = send(&state, request).await;
        assert_eq!(status, expected, "{body}");
        if status == StatusCode::OK {
            assert_eq!(body, r#"{"rejected":null}"#);
        }
    }
    drop(finish);
    let Command::AnswerWithFile {
        file_token,
        text,
        attachment,
        ..
    } = server.join().unwrap()
    else {
        panic!("wrong command");
    };
    assert_eq!(file_token, token);
    assert_eq!(text, "Use this one");
    assert!(std::path::Path::new(&attachment.path).starts_with(dir.path().join("uploads")));
    assert_eq!(std::fs::read(attachment.path).unwrap(), b"x,y");
}
