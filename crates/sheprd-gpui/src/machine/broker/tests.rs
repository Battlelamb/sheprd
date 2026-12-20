#![allow(clippy::unwrap_used)]
use super::*;
use sheprd_machine_broker_client::protocol::{
    LeaseId, LeaseInfo, LeaseRole, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, Reply, Request,
    WireResponse, read_frame, write_frame,
};
use std::{
    os::unix::net::UnixListener,
    sync::{Arc, Mutex},
    thread,
};

#[test]
fn preempt_on_missing_socket_is_silent_noop() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("does-not-exist.sock");
    preempt_on_socket(&missing, "work", 30);
}

#[test]
fn preempt_on_running_broker_sends_human_take_over() {
    let dir = tempfile::tempdir().unwrap();
    let socket_path = dir.path().join("broker.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();
    let received: Arc<Mutex<Vec<Request>>> = Arc::new(Mutex::new(Vec::new()));
    let received_server = Arc::clone(&received);

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let req: Request = read_frame(&mut stream, MAX_REQUEST_BYTES).unwrap();
        let machine = match &req {
            Request::TakeOver { machine, .. } => machine.clone(),
            other => panic!("expected TakeOver, got {other:?}"),
        };
        received_server.lock().unwrap().push(req);
        let reply = WireResponse::ok(Reply::Claimed {
            lease: LeaseInfo {
                lease_id: LeaseId::new("lease-human-1"),
                machine,
                owner: sheprd_human_owner(),
                role: LeaseRole::Driver,
                disposable: false,
                source_image: None,
                expires_in_seconds: 60,
                paused_for_human: None,
            },
        });
        write_frame(&mut stream, &reply, MAX_RESPONSE_BYTES).unwrap();
    });

    preempt_on_socket(&socket_path, "macos-dev", 60);
    server.join().unwrap();

    let captured = received.lock().unwrap();
    assert_eq!(captured.len(), 1);
    match &captured[0] {
        Request::TakeOver {
            machine,
            owner,
            ttl_seconds,
        } => {
            assert_eq!(machine, "macos-dev");
            assert_eq!(owner.kind, OwnerKind::Human);
            assert_eq!(owner.id, "sheprd-ui");
            assert_eq!(*ttl_seconds, Some(60));
        }
        other => panic!("unexpected request: {other:?}"),
    }
}

#[test]
fn interaction_throttle_coalesces_within_cooldown_and_separates_machines() {
    let mut map = HashMap::new();
    let t0 = Instant::now();
    assert!(should_send_interaction(&mut map, "mac-a", t0));
    assert!(!should_send_interaction(
        &mut map,
        "mac-a",
        t0 + Duration::from_secs(5)
    ));
    assert!(should_send_interaction(
        &mut map,
        "mac-b",
        t0 + Duration::from_secs(5)
    ));
    assert!(should_send_interaction(
        &mut map,
        "mac-a",
        t0 + INTERACTION_COOLDOWN
    ));
}

#[test]
fn mcp_config_snippets_are_valid_json_with_expected_fields() {
    let stdio = stdio_mcp_config(Path::new(
        "/Applications/Sheprd.app/Contents/MacOS/sheprd-machine-broker",
    ));
    let parsed: serde_json::Value = serde_json::from_str(&stdio).unwrap();
    assert_eq!(
        parsed["mcpServers"]["sheprd-vm"]["command"],
        "/Applications/Sheprd.app/Contents/MacOS/sheprd-machine-broker"
    );
    assert_eq!(parsed["mcpServers"]["sheprd-vm"]["args"], json!(["mcp"]));

    let http = http_mcp_config(DEFAULT_MCP_HTTP_URL, "shvm_test123");
    let parsed: serde_json::Value = serde_json::from_str(&http).unwrap();
    assert_eq!(parsed["mcpServers"]["sheprd-vm"]["type"], "http");
    assert_eq!(
        parsed["mcpServers"]["sheprd-vm"]["url"],
        DEFAULT_MCP_HTTP_URL
    );
    assert_eq!(
        parsed["mcpServers"]["sheprd-vm"]["headers"]["Authorization"],
        "Bearer shvm_test123"
    );
}

#[test]
fn count_active_tokens_ignores_revoked_and_missing_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokens.json");
    assert_eq!(count_active_tokens(&path), 0);

    std::fs::write(
        &path,
        r#"{"version":1,"tokens":[{"revoked":false},{"revoked":true},{"revoked":false}]}"#,
    )
    .unwrap();
    assert_eq!(count_active_tokens(&path), 2);
}

#[cfg(target_os = "macos")]
#[test]
fn resolves_bundled_and_standalone_menubar_paths() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Sheprd.app");
    let exe = app.join("Contents/MacOS/sheprd");
    let broker = app.join("Contents/MacOS/sheprd-machine-broker");
    let bundled = app.join("Contents/Helpers/SheprdVMMenuBar.app");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::create_dir_all(&bundled).unwrap();
    std::fs::write(&exe, b"stub").unwrap();
    std::fs::write(&broker, b"stub").unwrap();

    assert_eq!(broker_binary_from(&exe).as_deref(), Some(broker.as_path()));
    assert_eq!(
        bundled_menubar_from(&exe).as_deref(),
        Some(bundled.as_path())
    );

    let fake_home = dir.path().join("home");
    let standalone = fake_home.join("Applications/SheprdVMMenuBar.app");
    std::fs::create_dir_all(&standalone).unwrap();
    // Ignore global /Applications if present on developer's Mac; check home candidate.
    if !Path::new("/Applications/SheprdVMMenuBar.app").is_dir() {
        assert_eq!(
            standalone_menubar_in(Some(&fake_home), Some(&bundled)).as_deref(),
            Some(standalone.as_path())
        );
    }
}
