#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn an_unreachable_broker_is_reported() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session = ViewerSession::preview(dir.path().join("missing.sock"), "cast".into());
    let deadline = Instant::now() + Duration::from_secs(5);
    while matches!(session.state().status, ViewerStatus::Connecting) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(session.state().status, ViewerStatus::Failed(_)));
}

#[test]
fn only_an_agent_refusing_the_op_falls_back_to_screenshots() {
    let refused = |refusal| {
        sheprd_machine_broker_client::Error::Agent(agent::Error::Refused {
            refusal,
            message: "unknown op".into(),
        })
    };
    assert!(is_unknown_op(&refused(agent::Refusal::Invalid)));
    assert!(is_unknown_op(&refused(agent::Refusal::Unsupported)));
    assert!(!is_unknown_op(&refused(agent::Refusal::ScreenRecording)));
    assert!(!is_unknown_op(
        &sheprd_machine_broker_client::Error::Protocol("x")
    ));
}
