#![allow(clippy::unwrap_used)]
use super::*;

#[test]
fn a_lost_reply_or_restart_never_replays_a_reservation() {
    let dir = tempfile::tempdir().unwrap();
    let db = Receipts::new(dir.path());
    let key = [1; 32];
    let digest = [2; 32];
    let Reservation::Forward(command) = db.reserve(key, digest, 1).unwrap() else {
        panic!()
    };
    let db = Receipts::new(dir.path());
    assert!(matches!(
        db.reserve(key, digest, 2).unwrap(),
        Reservation::Existing(Outcome::Unknown)
    ));
    assert!(matches!(
        db.reserve(key, [3; 32], 3).unwrap(),
        Reservation::Existing(Outcome::Conflict)
    ));
    db.finish(key, command, Outcome::Accepted { command }, 4)
        .unwrap();
    assert!(
        matches!(db.reserve(key, digest, 5).unwrap(), Reservation::Existing(Outcome::Accepted { command: id }) if id == command)
    );
    assert!(db.read(KEEP_MS + 1).unwrap().is_empty());
}

#[test]
fn identical_messages_have_independent_scoped_receipts() {
    let phone = Device(crate::control::DeviceId("phone".into()));
    let other = Device(crate::control::DeviceId("other".into()));
    let id = Uuid::new_v4();
    let key = identity(&phone, "a", id);
    assert_ne!(key, identity(&phone, "b", id));
    assert_ne!(key, identity(&other, "a", id));
    assert_ne!(key, identity(&phone, "a", Uuid::new_v4()));
}

#[tokio::test]
async fn delivery_only_accepts_prompts_and_receipts_are_private_to_the_pairing() {
    use crate::web::tests::{get, post, send, signed_in, state};
    use axum::http::{StatusCode, header};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, token) = signed_in(&state, 1);
    let (_, other) = signed_in(&state, 2);
    let path = format!("/api/chat/missing/deliveries/{}", Uuid::new_v4());
    let mut body = json!({
        "target": {"epoch": Uuid::new_v4(), "agent": "Agent", "auto_accept": false},
        "prompt": {"command": "cancel"}
    });
    let submit = |body| {
        let mut req = post(&path, body);
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        req
    };
    assert_eq!(
        send(&state, submit(body.clone())).await.0,
        StatusCode::BAD_REQUEST
    );
    for action in [
        json!({"command":"edit_queued","id":Uuid::new_v4(),"edit_token":Uuid::new_v4(),
            "text":"edit","keep":[],"attachments":[]}),
        json!({"command":"answer_with_file","permission":4,"file_token":Uuid::new_v4(),
            "text":"reply","attachment":{"path":"file"}}),
    ] {
        body["prompt"] = action;
        assert_eq!(
            send(&state, submit(body.clone())).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    body["prompt"] = json!({"command": "prompt", "text": "hello"});
    let (status, _, reply) = send(&state, submit(body.clone())).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply, r#"{"status":"gone"}"#);
    body["prompt"]["text"] = json!("different");
    assert_eq!(
        send(&state, submit(body)).await.2,
        r#"{"status":"conflict"}"#
    );
    for (bearer, expected) in [(token, "gone"), (other, "unknown")] {
        let mut req = get(&path);
        req.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {bearer}").parse().unwrap(),
        );
        assert_eq!(
            send(&state, req).await.2,
            json!({"status": expected}).to_string()
        );
    }
}
