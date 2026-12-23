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
    assert!(preempt_on_socket(&missing, "work", 30, true).is_none());
    assert!(preempt_for_delete_on_socket(&missing, "work").is_none());
}

#[test]
fn preempt_on_running_broker_sends_preserving_human_take_over() {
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

    let lease = preempt_on_socket(&socket_path, "macos-dev", 60, true).unwrap();
    assert!(!lease.disposable);
    server.join().unwrap();

    let captured = received.lock().unwrap();
    assert_eq!(captured.len(), 1);
    match &captured[0] {
        Request::TakeOver {
            machine,
            owner,
            ttl_seconds,
            keep_machine,
            keep_driver,
        } => {
            assert_eq!(machine, "macos-dev");
            assert_eq!(owner.kind, OwnerKind::Human);
            assert_eq!(owner.id, "sheprd-ui");
            assert_eq!(*ttl_seconds, Some(60));
            assert!(*keep_machine, "Sheprd takeover must preserve the machine");
            assert!(*keep_driver, "an agent waits while the person looks");
        }
        other => panic!("unexpected request: {other:?}"),
    }
}

#[test]
fn preempt_for_delete_holds_lease_until_explicit_release_and_fallback_renews_legacy_disposable() {
    let dir = tempfile::tempdir().unwrap();
    let socket_path = dir.path().join("broker.sock");
    let listener = UnixListener::bind(&socket_path).unwrap();
    let received: Arc<Mutex<Vec<Request>>> = Arc::new(Mutex::new(Vec::new()));
    let received_server = Arc::clone(&received);

    let server = thread::spawn(move || {
        // Connection 1: TakeOver for delete (must NOT release on this connection).
        let (mut s1, _) = listener.accept().unwrap();
        let req1: Request = read_frame(&mut s1, MAX_REQUEST_BYTES).unwrap();
        received_server.lock().unwrap().push(req1);
        let claimed = WireResponse::ok(Reply::Claimed {
            lease: LeaseInfo {
                lease_id: LeaseId::new("lease-del-1"),
                machine: "clone-1".into(),
                owner: sheprd_human_owner(),
                role: LeaseRole::Driver,
                disposable: false,
                source_image: None,
                expires_in_seconds: DELETE_TTL_SECONDS,
                paused_for_human: None,
            },
        });
        write_frame(&mut s1, &claimed, MAX_RESPONSE_BYTES).unwrap();

        // Connection 2: Release only after deletion completes.
        let (mut s2, _) = listener.accept().unwrap();
        let req2: Request = read_frame(&mut s2, MAX_REQUEST_BYTES).unwrap();
        received_server.lock().unwrap().push(req2);
        let released = WireResponse::ok(Reply::Released {
            machine: "clone-1".into(),
            deleted: false,
        });
        write_frame(&mut s2, &released, MAX_RESPONSE_BYTES).unwrap();

        // Connection 3: older broker replies with disposable = true; renewal follows.
        let (mut s3, _) = listener.accept().unwrap();
        let req3: Request = read_frame(&mut s3, MAX_REQUEST_BYTES).unwrap();
        received_server.lock().unwrap().push(req3);
        let legacy_claimed = WireResponse::ok(Reply::Claimed {
            lease: LeaseInfo {
                lease_id: LeaseId::new("lease-legacy-1"),
                machine: "clone-2".into(),
                owner: sheprd_human_owner(),
                role: LeaseRole::Driver,
                disposable: true,
                source_image: Some("golden".into()),
                expires_in_seconds: 30,
                paused_for_human: None,
            },
        });
        write_frame(&mut s3, &legacy_claimed, MAX_RESPONSE_BYTES).unwrap();

        let (mut s4, _) = listener.accept().unwrap();
        let req4: Request = read_frame(&mut s4, MAX_REQUEST_BYTES).unwrap();
        received_server.lock().unwrap().push(req4);
        let renewed = WireResponse::ok(Reply::Renewed {
            lease: LeaseInfo {
                lease_id: LeaseId::new("lease-legacy-1"),
                machine: "clone-2".into(),
                owner: sheprd_human_owner(),
                role: LeaseRole::Driver,
                disposable: true,
                source_image: Some("golden".into()),
                expires_in_seconds: 30,
                paused_for_human: None,
            },
        });
        write_frame(&mut s4, &renewed, MAX_RESPONSE_BYTES).unwrap();
    });

    // Lease must remain held until `release_delete_hold` runs after deletion.
    let hold = preempt_for_delete_on_socket(&socket_path, "clone-1").unwrap();
    assert_eq!(hold.lease_id.as_str(), "lease-del-1");
    assert_eq!(
        received.lock().unwrap().len(),
        1,
        "preempt_for_delete must NOT release the human lease before deletion completes"
    );
    release_delete_hold(Some(hold), true);

    let mut tracked = HashMap::new();
    record_preempted_lease(&mut tracked, &socket_path, "clone-2", 30, true);
    assert!(
        tracked.contains_key("clone-2"),
        "still-disposable lease from older broker must be tracked for renewal"
    );
    renew_tracked_leases(
        &mut tracked,
        &socket_path,
        Instant::now() + Duration::from_secs(20),
    );
    assert!(tracked.contains_key("clone-2"));

    server.join().unwrap();
    let captured = received.lock().unwrap();
    assert_eq!(captured.len(), 4);
    assert!(matches!(captured[0], Request::TakeOver { .. }));
    assert!(matches!(captured[1], Request::Release { .. }));
    assert!(matches!(captured[3], Request::Renew { .. }));
}

#[test]
fn parses_service_status_output_without_mistaking_uninstalled_socket() {
    assert_eq!(
        parse_service_status_output(
            "installed=true running=true path=/Users/test/Library/LaunchAgents/so.pen.sheprd.machine-broker.plist\n"
        ),
        Some((true, true))
    );
    assert_eq!(
        parse_service_status_output("installed=true running=false path=/tmp/x.plist\n"),
        Some((true, false))
    );
    // Even if running=true appeared while installed=false, service running is false.
    assert_eq!(
        parse_service_status_output("installed=false running=true path=/tmp/x.plist\n"),
        Some((false, false))
    );
    assert_eq!(parse_service_status_output("unexpected output"), None);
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
