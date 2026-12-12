//! `/api/v2/new/recent`: a phone says what it made a workspace with, and
//! Home tells every other phone.

use super::*;
use crate::control::recent_workspace::RecentWorkspace;
use serde_json::{Value, json};

fn put(body: &Value) -> HttpRequest<Body> {
    HttpRequest::put("/api/v2/new/recent")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ORIGIN, ORIGIN)
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn with_bearer(token: &str, mut request: HttpRequest<Body>) -> HttpRequest<Body> {
    request.headers_mut().insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    request
}

#[tokio::test]
async fn it_needs_a_session() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let made = json!({"folder": "/code/api"});
    assert_eq!(send(&state, put(&made)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(state.recent_workspace.current(), RecentWorkspace::default());
}

#[tokio::test]
async fn another_phone_hears_of_the_last_workspace_made() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, one) = signed_in(&state, 1);
    let (_, other) = signed_in(&state, 2);
    let home = |token: String| {
        let state = state.clone();
        async move {
            let (_, _, body) = send(&state, with_bearer(&token, get("/api/v2/home"))).await;
            serde_json::from_str::<Value>(&body).unwrap()["recent_workspace"].clone()
        }
    };
    assert_eq!(home(other.clone()).await, Value::Null, "none made yet");

    let made = json!({
        "folder": "/code/api", "project": "api", "start": "new_branch",
        "opens": "chat", "agent": "codex", "backend": "tmux", "least_busy": true,
    });
    let (status, _, _) = send(&state, with_bearer(&one, put(&made))).await;
    assert_eq!(status, StatusCode::OK);
    let heard = home(other.clone()).await;
    assert_eq!(heard["folder"], json!("/code/api"));
    assert_eq!(heard["backend"], "tmux");
    assert_eq!(heard["agent"], json!("codex"));
    assert_eq!(heard["least_busy"], json!(true));

    // Made later, it stands however the phone's clock runs.
    let later = json!({"folder": "/code/web", "updated_ms": 1});
    let (_, _, body) = send(&state, with_bearer(&other, put(&later))).await;
    let stands: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(stands["folder"], json!("/code/web"));
    assert!(stands["updated_ms"].as_u64() > heard["updated_ms"].as_u64());
    assert!(stands["updated_ms"].as_u64().unwrap() < u64::MAX);
    assert_eq!(home(one).await["folder"], json!("/code/web"));

    let saved: RecentWorkspace =
        crate::app::edited::load(&crate::app::recent_workspace::file(dir.path()));
    assert_eq!(saved.folder, "/code/web", "it outlives the daemon");
}

#[tokio::test]
async fn one_with_nothing_to_remember_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, token) = signed_in(&state, 1);
    for made in [
        json!({"folder": "/code/api", "backend": "a".repeat(201)}),
        json!({"folder": " "}),
        json!({"folder": "/code/\napi"}),
        json!({"folder": "/code/api", "agent": "a".repeat(201)}),
    ] {
        let (status, _, _) = send(&state, with_bearer(&token, put(&made))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{made}");
    }
    assert_eq!(state.recent_workspace.current(), RecentWorkspace::default());
}
