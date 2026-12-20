#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{ControllerConfig, MenuController};
use crate::model::MenuAction;
use std::{
    net::SocketAddr,
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

#[test]
fn controller_embeds_broker_mints_tokens_and_runs_emergency_disconnect() {
    let dir = TempDir::new().unwrap();
    let config = ControllerConfig {
        socket_path: dir.path().join("broker.sock"),
        tokens_path: dir.path().join("tokens.json"),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        embed_broker_if_offline: true,
        mcp_http_bind: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
    };

    let controller = MenuController::start(config);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = controller.snapshot();
        if snap.connected && snap.mcp_http_url.is_some() {
            assert!(snap.embedded_broker);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "embedded broker did not come online"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Create and copy a bearer token.
    controller.dispatch(MenuAction::CreateAndCopyBearerToken);
    let token = loop {
        if let Some(text) = controller.take_clipboard() {
            break text;
        }
        assert!(Instant::now() < deadline, "token not copied to clipboard");
        thread::sleep(Duration::from_millis(25));
    };
    assert!(token.starts_with("shvm_"));
    loop {
        if controller.snapshot().active_tokens == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "active_tokens did not update to 1"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Copy stdio MCP config JSON.
    controller.dispatch(MenuAction::CopyStdioMcpConfig);
    let stdio_json = loop {
        if let Some(text) = controller.take_clipboard() {
            break text;
        }
        assert!(Instant::now() < deadline, "stdio config not copied");
        thread::sleep(Duration::from_millis(25));
    };
    assert!(stdio_json.contains("\"sheprd-vm\""));

    // Emergency Disconnect revokes all tokens cleanly.
    controller.dispatch(MenuAction::EmergencyDisconnect);
    let disconnect_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = controller.snapshot();
        if snap.active_tokens == 0
            && snap
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Emergency Disconnect"))
        {
            break;
        }
        assert!(
            Instant::now() < disconnect_deadline,
            "emergency disconnect did not complete: {:?}",
            snap.notice
        );
        thread::sleep(Duration::from_millis(25));
    }

    controller.shutdown();
}
