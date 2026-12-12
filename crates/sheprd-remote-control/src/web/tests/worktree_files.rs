use super::*;
use crate::hub::Workspace;
use serde_json::{Value, json};

fn post(token: &str, body: Value) -> HttpRequest<Body> {
    HttpRequest::post("/api/v2/workspaces/topic/files")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn a_paired_phone_must_hold_the_current_checkout_to_read_or_save() {
    let auth = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().canonicalize().unwrap();
    crate::native::changes::local::git(&cwd, &["init", "-q", "-b", "topic"]).unwrap();
    let path = cwd.join("sample.txt");
    std::fs::write(&path, "before").unwrap();
    let layout = Layout {
        connected: true,
        boot: "current".into(),
        working: 0,
        workspaces: vec![Workspace {
            id: "topic".into(),
            label: "test".into(),
            branch: Some("topic".into()),
            cwd: cwd.to_str().unwrap().into(),
            worktree: None,
            session: None,
            chats: vec![],
            terminals: vec![],
        }],
    };
    let state = state_with(auth.path(), Hub::offline(layout));
    let (_, token) = signed_in(&state, 3);
    let probe = json!({"action":"probe","branch":"topic"});
    assert_eq!(
        send(&state, post("wrong", probe.clone())).await.0,
        StatusCode::UNAUTHORIZED
    );
    let request = async |value| {
        let (status, _, body) = send(&state, post(&token, value)).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_str::<Value>(&body).unwrap()
    };
    let checkout = request(probe).await["checkout"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!checkout.is_empty());
    let mut body = json!({"action":"read","branch":"topic","checkout":"stale","path":"sample.txt"});
    assert_eq!(request(body.clone()).await["error"], "moved");
    body["checkout"] = json!(checkout);
    let read = request(body.clone()).await;
    assert_eq!(read["document"]["text"], "before");
    body["revision"] = read["document"]["revision"].clone();
    body["action"] = json!("save");
    body["text"] = json!("after");
    assert_eq!(request(body.clone()).await["document"]["text"], "after");
    assert_eq!(request(body).await["error"], "conflict");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "after");
}
