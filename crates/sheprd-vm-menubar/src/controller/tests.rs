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

#[test]
fn copy_http_config_does_not_mint_token_when_endpoint_is_unreachable() {
    let dir = TempDir::new().unwrap();
    // Pick an unused port by binding and dropping a listener immediately.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let unused_addr = probe.local_addr().unwrap();
    drop(probe);

    let config = ControllerConfig {
        socket_path: dir.path().join("missing-broker.sock"),
        tokens_path: dir.path().join("tokens.json"),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        embed_broker_if_offline: false,
        mcp_http_bind: Some(unused_addr),
    };

    let controller = MenuController::start(config);
    controller.dispatch(MenuAction::CopyHttpMcpConfig);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snap = controller.snapshot();
        if snap
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("no HTTP MCP server reachable"))
        {
            assert_eq!(snap.active_tokens, 0);
            assert!(controller.take_clipboard().is_none());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected unreachable HTTP error, got: {:?}",
            snap.last_error
        );
        thread::sleep(Duration::from_millis(25));
    }
    controller.shutdown();
}

#[test]
fn probe_http_mcp_health_reads_split_headers_and_body() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut req = [0u8; 256];
        let _ = stream.read(&mut req);
        let body = br#"{"ok":true,"host_control":"impossible"}"#;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes()).unwrap();
        stream.flush().unwrap();
        thread::sleep(Duration::from_millis(30));
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
    });
    assert!(super::probe_http_mcp_health(addr));
    server.join().unwrap();
}
