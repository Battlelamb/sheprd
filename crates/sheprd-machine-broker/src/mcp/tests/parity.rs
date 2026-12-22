#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::{Arc, BrokerEngine, InProcessTransport, MockBackend};
#[cfg(unix)]
use super::{BrokerMcpHandler, Owner, OwnerKind};
use super::{TcpStream, Write, send_http};
#[cfg(unix)]
use serde_json::Value;
use serde_json::json;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use sheprd_mcp::Content;
#[cfg(unix)]
use sheprd_mcp::{Call, Handler, ToolResult};
use std::{
    io::{BufRead, BufReader, Read},
    net::SocketAddr,
    time::Duration,
};

pub(super) fn watch(addr: SocketAddr, token: &str, id: &str, name: &str) -> BufReader<TcpStream> {
    let request = |token: &str, id: &str, name: &str| {
        format!(
            "GET /mcp/watch HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nMcp-Session-Id: {id}\r\nX-Sheprd-Machine: {name}\r\n\r\n"
        )
    };
    assert_eq!(send_http(addr, &request("invalid", id, name)).0, 401);
    assert_eq!(send_http(addr, &request(token, "unknown", name)).0, 404);
    assert_eq!(send_http(addr, &request(token, id, "not-claimed")).0, 403);
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .write_all(request(token, id, name).as_bytes())
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with("HTTP/1.1 200"));
    for _ in 0..2 {
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
    }
    let mut magic = [0; 2];
    reader.read_exact(&mut magic).unwrap();
    assert_eq!(magic, [255, 216]);
    assert_eq!(send_http(addr, &request(token, id, name)).0, 409);
    reader
}

#[cfg(unix)]
fn call(handler: &mut impl Handler, name: &str, mut args: Value) -> ToolResult {
    args["name"] = "dev-mac".into();
    handler
        .call(Call {
            name: name.into(),
            arguments: args.as_object().unwrap().clone(),
            client: None,
        })
        .unwrap()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn claimed_controls_observe_scale_and_stop_for_human() {
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let owner = Owner::new("test", "Test", OwnerKind::Agent).unwrap();
    let mut h = BrokerMcpHandler::new(InProcessTransport::new(engine.clone()), owner, false, None);
    let catalog = h.tools();
    for tool in [
        "vm_settings",
        "vm_configure",
        "vm_frame",
        "vm_file_read",
        "vm_file_write",
        "vm_clipboard_read",
        "vm_clipboard_write",
    ] {
        assert!(catalog.iter().any(|t| t.name == tool));
        assert!(
            call(
                &mut h,
                tool,
                json!({"path":"/a","data":"YQ==","text":"x","cpus":2})
            )
            .is_error
        );
    }
    assert!(engine.backend().recorded_calls().is_empty());
    assert!(!call(&mut h, "vm_claim", json!({})).is_error);
    assert!(call(&mut h, "vm_settings", json!({"cpus":2})).is_error);
    for args in [
        json!({}),
        json!({"cpus":0}),
        json!({"memory_gib":65536}),
        json!({"display":"3x4"}),
    ] {
        assert!(call(&mut h, "vm_configure", args).is_error);
    }
    let settings = call(
        &mut h,
        "vm_configure",
        json!({"cpus":6,"display":"1920x1080"}),
    )
    .structured_content
    .unwrap();
    assert_eq!(settings["memory_gib"], 8);
    assert_eq!(settings["cpus"], 6);
    assert_eq!(settings["display"], "1920x1080");
    assert!(!call(&mut h, "vm_settings", json!({})).is_error);
    let shot = call(&mut h, "vm_frame", json!({}));
    assert!(matches!(&shot.content[0],Content::Image{mime_type,..} if mime_type=="image/jpeg"));
    let data = shot.structured_content.unwrap();
    assert_eq!(data["click_scale"], 4.0);
    let same = call(&mut h, "vm_frame", json!({"since":data["hash"]}));
    assert_eq!(same.structured_content.unwrap()["changed"], false);
    let click = call(&mut h, "vm_click", json!({"x":75,"y":33}));
    assert_eq!(click.structured_content.unwrap()["x"], 300);
    // A client cannot suppress a fresh observation with an unrelated hash.
    let changed = call(&mut h, "vm_frame", json!({"since":"unrelated"}));
    assert_eq!(changed.structured_content.unwrap()["changed"], true);
    assert!(!call(&mut h, "vm_pause_for_human", json!({"reason":"login"})).is_error);
    let before = engine.backend().recorded_calls().len();
    for tool in [
        "vm_frame",
        "vm_settings",
        "vm_clipboard_read",
        "vm_file_read",
        "vm_screenshot",
    ] {
        assert!(call(&mut h, tool, json!({"path":"/a"})).is_error);
    }
    assert_eq!(engine.backend().recorded_calls().len(), before);
    assert!(!call(&mut h, "vm_release", json!({})).is_error);
}

#[test]
fn refuse_malformed_frames() {
    use super::super::desktop::Frame;
    for payload in [
        json!({"ok":true,"hash":"x","width":1,"height":1}),
        json!({"ok":true,"hash":"x","width":1,"height":1,"jpeg":"%%"}),
        json!({"ok":true,"hash":"x","width":1,"height":1,"jpeg":"YWJj"}),
        json!({"ok":true,"hash":"x","width":999999,"height":1}),
    ] {
        assert!(Frame::parse(payload, None).is_err());
    }
}

// Exercise the exact argv produced by the MCP bridge. Only the file fixture
// may execute a helper, confined to a test directory. Never use a clipboard.
#[cfg(unix)]
#[test]
fn guest_transfer_round_trip() {
    use super::super::{BrokerTransport, TransportError};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use sheprd_machine_broker_client::protocol::{LeaseId, Reply, Request};
    use sheprd_machine_protocol::Request as AgentRequest;

    struct Fixture {
        path: String,
        clipboard: String,
    }
    impl BrokerTransport for Fixture {
        fn call(&mut self, request: Request) -> Result<Reply, TransportError> {
            if matches!(request, Request::Release { .. }) {
                return Ok(Reply::Released {
                    machine: "dev-mac".into(),
                    deleted: false,
                });
            }
            let Request::Agent {
                request: AgentRequest::Exec { argv, .. },
                ..
            } = request
            else {
                panic!("expected guest exec")
            };
            assert_eq!(argv[0], "/usr/bin/perl");
            let (status, stdout) = if argv[3].contains("pbcopy") {
                if argv[5] == "write" {
                    self.clipboard.clone_from(&argv[6]);
                    (0, String::new())
                } else {
                    (0, self.clipboard.clone())
                }
            } else {
                assert_eq!(argv[6], self.path);
                let out = sheprd_client::new_command(&argv[0])
                    .args(&argv[1..])
                    .output()
                    .unwrap();
                assert!(
                    out.stderr.is_empty(),
                    "{:?}",
                    String::from_utf8_lossy(&out.stderr)
                );
                (
                    out.status.code().unwrap(),
                    String::from_utf8(out.stdout).unwrap(),
                )
            };
            Ok(Reply::Agent {
                payload: json!({"ok":true,"status":status,"stdout":stdout,"stderr":"","timed_out":false,"truncated":false}),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join("literal $(false) ' file")
        .to_string_lossy()
        .into_owned();
    let owner = Owner::new("test", "Test", OwnerKind::Agent).unwrap();
    let mut h = BrokerMcpHandler::new(
        Fixture {
            path: path.clone(),
            clipboard: String::new(),
        },
        owner,
        false,
        None,
    );
    let id: LeaseId = serde_json::from_value(json!("a".repeat(32))).unwrap();
    h.leases.insert("dev-mac".into(), id);
    let chunk = STANDARD.encode([255; 49152]);
    for args in [
        json!({"path":"relative","data":"YQ=="}),
        json!({"path":path,"data":"%%"}),
        json!({"path":path,"data":"x".repeat(65537)}),
    ] {
        assert!(call(&mut h, "vm_file_write", args).is_error);
    }
    let create = json!({"path":path,"data":chunk});
    assert!(!call(&mut h, "vm_file_write", create.clone()).is_error);
    assert!(call(&mut h, "vm_file_write", create).is_error);
    assert!(
        call(
            &mut h,
            "vm_file_write",
            json!({"path":path,"data":"YQ==","offset":1})
        )
        .is_error
    );
    assert!(
        !call(
            &mut h,
            "vm_file_write",
            json!({"path":path,"data":"AAE=","offset":49152})
        )
        .is_error
    );
    let first = call(&mut h, "vm_file_read", json!({"path":path}))
        .structured_content
        .unwrap();
    assert_eq!(first["data"], chunk);
    assert_eq!(first["eof"], false);
    let last = call(
        &mut h,
        "vm_file_read",
        json!({"path":path,"offset":first["next_offset"]}),
    )
    .structured_content
    .unwrap();
    assert_eq!(last["data"], "AAE=");
    assert_eq!(last["eof"], true);
    for text in ["", "café\n雪\n", "  "] {
        assert!(!call(&mut h, "vm_clipboard_write", json!({"text":text})).is_error);
        assert_eq!(
            call(&mut h, "vm_clipboard_read", json!({}))
                .structured_content
                .unwrap()["text"],
            text
        );
    }
    assert!(
        call(
            &mut h,
            "vm_clipboard_write",
            json!({"text":"x".repeat(24577)})
        )
        .is_error
    );
}
