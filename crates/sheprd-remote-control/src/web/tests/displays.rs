//! Tests for `Home.displays` publication and conditional JPEG frames from
//! `GET /api/v2/displays/{id}/frame`.

use super::*;
use crate::control::{
    Request, Response,
    displays::{DisplaySession, DisplaySessions},
    machines::{FrameAnswer, FrameFailure, MachineSession, MachineSessions},
};
use base64::Engine as _;

fn sample_jpeg() -> String {
    // Valid minimal 4x6 SOF0 JPEG header + EOI.
    let mut raw = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
    raw.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    raw.extend_from_slice(&6u16.to_be_bytes());
    raw.extend_from_slice(&4u16.to_be_bytes());
    raw.extend_from_slice(&[0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
    base64::engine::general_purpose::STANDARD.encode(raw)
}

fn signed(path: &str, token: &str) -> HttpRequest<Body> {
    HttpRequest::get(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn publishes_displays_and_serves_conditional_jpeg_frames() {
    let dir = tempfile::Builder::new()
        .prefix("displays")
        .tempdir()
        .unwrap();
    let state = state(dir.path());
    let (_, token) = signed_in(&state, 11);
    let (stop, _) = tokio::sync::watch::channel(false);
    let boot_id = state.hub.layout().boot.clone();

    let sessions = DisplaySessions {
        boot_id,
        simulators: vec![],
        displays: vec![DisplaySession {
            id: "dsp-0102030405060708".into(),
            target: "android:R3CT10ABCDE".into(),
            kind: "android_device".into(),
            label: "Pixel 9 Pro".into(),
            state: "device".into(),
            host: Some("linux-dev".into()),
            host_id: Some("ssh:linux-dev".into()),
            model: Some("Pixel 9 Pro".into()),
            panes: vec!["p-1".into()],
            action_seq: 3,
            last_action: Some("Tapping (540, 1200)".into()),
        }],
    };
    assert!(sessions.valid());

    let reply = crate::server::answer_for_tests(
        &state,
        &stop,
        Request::Displays {
            snapshot: sessions.clone(),
        },
    );
    assert!(matches!(reply, Response::Done));

    // Home lists the active Android display.
    let (status, _, body) = send(&state, signed("/api/v2/home", &token)).await;
    assert_eq!(status, StatusCode::OK);
    let home: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(home["displays"][0]["id"], "dsp-0102030405060708");
    assert_eq!(home["displays"][0]["kind"], "android_device");
    assert_eq!(home["displays"][0]["last_action"], "Tapping (540, 1200)");

    // Unknown display returns 404.
    let (status, _, _) = send(&state, signed("/api/v2/displays/unknown/frame", &token)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Phone requests a frame; supervisor polls DisplayFrameAsks and answers.
    let ask_state = state.clone();
    let ask_stop = stop.clone();
    let responder = tokio::task::spawn_blocking(move || {
        let Response::DisplayFrameAsks { asks } =
            crate::server::answer_for_tests(&ask_state, &ask_stop, Request::DisplayFrameAsks)
        else {
            panic!("expected DisplayFrameAsks");
        };
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].target, "android:R3CT10ABCDE");
        assert_eq!(asks[0].host.as_deref(), Some("ssh:linux-dev"));
        let _ = crate::server::answer_for_tests(
            &ask_state,
            &ask_stop,
            Request::DisplayFrameAnswer {
                id: asks[0].id,
                answer: FrameAnswer::Frame {
                    hash: "hash-a1".into(),
                    width: 1080,
                    height: 2400,
                    jpeg: Some(sample_jpeg()),
                },
            },
        );
    });

    let (status, headers, _) = send(
        &state,
        signed(
            "/api/v2/displays/dsp-0102030405060708/frame?width=640&quality=55",
            &token,
        ),
    )
    .await;
    responder.await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("etag").unwrap(), "\"hash-a1\"");
    assert_eq!(headers.get("x-sheprd-screen-width").unwrap(), "1080");
    assert_eq!(headers.get("x-sheprd-screen-height").unwrap(), "2400");

    // Conditional request matching ETag returns 304 Not Modified from cache (0 bytes).
    let (status, _, body) = send(
        &state,
        signed(
            "/api/v2/displays/dsp-0102030405060708/frame?width=640&quality=55&since=hash-a1",
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(body.is_empty());

    // Failure propagates cleanly as 503.
    let fail_state = state.clone();
    let fail_stop = stop.clone();
    let responder = tokio::task::spawn_blocking(move || {
        let Response::DisplayFrameAsks { asks } =
            crate::server::answer_for_tests(&fail_state, &fail_stop, Request::DisplayFrameAsks)
        else {
            panic!("expected DisplayFrameAsks");
        };
        let _ = crate::server::answer_for_tests(
            &fail_state,
            &fail_stop,
            Request::DisplayFrameAnswer {
                id: asks[0].id,
                answer: FrameAnswer::Failed {
                    failure: FrameFailure::Unavailable,
                },
            },
        );
    });
    let (status, _, _) = send(
        &state,
        signed(
            "/api/v2/displays/dsp-0102030405060708/frame?width=960&quality=70",
            &token,
        ),
    )
    .await;
    responder.await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn direct_bound_display_wins_over_workspace_vm() {
    let dir = tempfile::Builder::new()
        .prefix("displays-order")
        .tempdir()
        .unwrap();
    let state = state(dir.path());
    let boot = state.hub.layout().boot.clone();
    state.machines.send_replace(Arc::new(MachineSessions {
        boot_id: boot.clone(),
        machines: vec![MachineSession {
            name: "workspace-vm".into(),
            os: "linux".into(),
            state: "running".into(),
            host: None,
            host_id: None,
            panes: vec!["w1:vm-pane".into()],
            workspaces: vec!["w1".into()],
            action_seq: 0,
            last_action: None,
        }],
    }));
    state.displays.send_replace(Arc::new(DisplaySessions {
        boot_id: boot.clone(),
        simulators: vec![],
        displays: vec![DisplaySession {
            id: "dsp-pixel".into(),
            target: "android:emulator-5554".into(),
            kind: "android_device".into(),
            label: "Pixel 9".into(),
            state: "device".into(),
            host: None,
            host_id: None,
            model: Some("Pixel 9".into()),
            panes: vec!["w1:android-pane".into()],
            action_seq: 1,
            last_action: None,
        }],
    }));

    // Chat bound directly to the Android display must not be hidden by the workspace VM.
    let (vm, display) = fragments::active_live_for(&state, &boot, "w1:android-pane", "w1");
    assert!(vm.is_none());
    assert_eq!(display.as_ref().map(|d| d.id.as_str()), Some("dsp-pixel"));

    // Chat bound directly to the VM still resolves to the VM.
    let (vm, display) = fragments::active_live_for(&state, &boot, "w1:vm-pane", "w1");
    assert_eq!(vm.as_ref().map(|m| m.name.as_str()), Some("workspace-vm"));
    assert!(display.is_none());

    // Unbound chat in the same workspace falls back to the workspace VM.
    let (vm, display) = fragments::active_live_for(&state, &boot, "w1:other", "w1");
    assert_eq!(vm.as_ref().map(|m| m.name.as_str()), Some("workspace-vm"));
    assert!(display.is_none());
}

#[tokio::test]
async fn simulator_live_requires_pairing_pane_boot_and_managed_input() {
    use crate::control::device_live::{Answer, Session};
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (device, token) = signed_in(&state, 8);
    let id = "f558c705-c75d-4bde-ae11-f3db5cf02d44";
    let mut snapshot = DisplaySessions {
        boot_id: "old".into(),
        displays: vec![],
        simulators: vec![Session {
            id: id.into(),
            label: "Pixel".into(),
            pane: "chat".into(),
            ios: false,
            managed: false,
        }],
    };
    let post = |pane: &str, kind: &str, token: &str| {
        HttpRequest::post(format!("/api/v2/simulators/{id}/live"))
        .header(header::AUTHORIZATION,format!("Bearer {token}"))
        .header(header::CONTENT_TYPE,"application/json")
        .body(Body::from(serde_json::json!({"session":"2a9c9059-1054-42da-8542-d77396337d65","pane":pane,"frame":0,"action":{"kind":kind}}).to_string())).unwrap()
    };
    state.displays.send_replace(Arc::new(snapshot.clone()));
    assert_eq!(
        send(&state, post("chat", "watch", &token)).await.0,
        StatusCode::NOT_FOUND
    );
    snapshot.boot_id = state.hub.layout().boot.clone();
    state.displays.send_replace(Arc::new(snapshot));
    assert_eq!(
        send(&state, post("other", "watch", &token)).await.0,
        StatusCode::NOT_FOUND
    );
    assert!(
        !send(&state, post("chat", "watch", "bad"))
            .await
            .0
            .is_success()
    );
    for op in ["claim", "rotate"] {
        assert_eq!(
            send(&state, post("chat", op, &token)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    state.changes.seen();
    let host = state.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let ask = host
            .changes
            .take_simulator(std::time::Duration::from_secs(2))
            .unwrap();
        assert_eq!(ask.device, device);
        assert_eq!(ask.target, id);
        host.changes.answer_simulator(ask.id, Answer::Waiting);
    });
    let (status, _, body) = send(&state, post("chat", "watch", &token)).await;
    worker.await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Answer>(&body).unwrap(),
        Answer::Waiting
    );
}
