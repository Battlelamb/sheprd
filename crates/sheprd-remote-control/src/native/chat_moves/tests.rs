use super::*;
use crate::web::tests::{post, send, signed_in, state};
use axum::http::{StatusCode, header};

#[test]
fn chat_moves_have_a_distinct_fleet_purpose() {
    use crate::control::fleet::removal::{
        PURPOSE_FOLLOW, PURPOSE_REMOVAL, PURPOSE_SSH, PURPOSE_SYNC,
    };
    use crate::fleet::spread::mcp::PURPOSE_MCP;

    for other in [
        PURPOSE_SSH,
        PURPOSE_REMOVAL,
        PURPOSE_SYNC,
        PURPOSE_FOLLOW,
        PURPOSE_MCP,
    ] {
        assert_ne!(PURPOSE, other);
    }
}

#[tokio::test]
async fn paired_phone_alone_cannot_authorize_a_move() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state = state(dir.path());
    let path = "/api/v2/chat-moves";
    let request = json!({"action":"grant","source":"00".repeat(32)});
    assert_eq!(
        send(&state, post(path, request.clone())).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, token) = signed_in(&state, 31);
    let mut authenticated = post(path, request);
    authenticated
        .headers_mut()
        .insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
    let (_, _, body) = send(&state, authenticated).await;
    let reply: Value = serde_json::from_str(&body)?;
    assert_eq!(reply["phase"], "failed");
    assert!(state.chat_moves.grants.lock().await.is_empty());
    Ok(())
}

#[tokio::test]
async fn cancelled_upload_cannot_cross_the_commit_boundary() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state = state(dir.path());
    let (device, _) = signed_in(&state, 27);
    let id = ThreadId::random();
    let mut j = Job::completed(Uuid::new_v4(), device, "target".into());
    j.phase = Phase::Copying;
    j.cancel = true;
    assert_eq!(j.view()["phase"], "cancelling");
    state.chat_moves.moves.lock().await.insert(id, j);
    assert!(matches!(
        step(&state, id, Phase::Verifying).await,
        Err(Error::Cancelled)
    ));
    Ok(())
}

#[test]
fn start_requires_an_explicit_clone_choice() {
    let mut input = json!({"action":"start","job":Uuid::new_v4(),"pane":"core:test","choice":0});
    assert!(serde_json::from_value::<Request>(input.clone()).is_err());
    input["clone"] = json!(false);
    assert!(matches!(
        serde_json::from_value::<Request>(input),
        Ok(Request::Start { clone: false, .. })
    ));
}
