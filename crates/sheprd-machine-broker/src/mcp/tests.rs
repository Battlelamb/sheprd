#![allow(clippy::unwrap_used, clippy::expect_used)]

mod context;
mod parity;
#[cfg(unix)]
mod paused;

use super::{
    BrokerMcpHandler, InProcessTransport,
    http::{HttpMcpConfig, serve_http},
    serve_stdio,
};
use crate::{
    Error, Result,
    auth::TokenStore,
    backend::{Backend, BackendMachine},
    engine::BrokerEngine,
};
use base64::Engine as _;
use serde_json::{Value, json};
use sheprd_machine_broker_client::protocol::{
    CapacityInfo, GuestOs, ImageInfo, MachineState, Owner, OwnerKind, Request,
};
use sheprd_machine_host::Name;
use sheprd_machine_protocol::Request as AgentRequest;
use std::{
    collections::BTreeMap,
    io::{BufReader, Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
};
use tempfile::TempDir;

struct MockBackend {
    machines: Mutex<BTreeMap<String, BackendMachine>>,
    images: Mutex<BTreeMap<String, ImageInfo>>,
    agent_calls: Mutex<Vec<(String, AgentRequest)>>,
    png_b64: String,
    limit: u32,
}

impl MockBackend {
    fn new(limit: u32) -> Self {
        let mut img = image::RgbImage::new(2560, 1440);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x % 256) as u8, (y % 256) as u8, 64]);
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png);

        let mut machines = BTreeMap::new();
        machines.insert(
            "dev-mac".into(),
            BackendMachine {
                name: "dev-mac".into(),
                guest_os: GuestOs::Macos,
                state: MachineState::Stopped,
                saved: false,
                ready: true,
                disk_bytes: 20_000_000_000,
            },
        );
        let mut images = BTreeMap::new();
        images.insert(
            "macos-base".into(),
            ImageInfo {
                name: "macos-base".into(),
                guest_os: GuestOs::Macos,
                disk_bytes: 15_000_000_000,
            },
        );
        Self {
            machines: Mutex::new(machines),
            images: Mutex::new(images),
            agent_calls: Mutex::new(Vec::new()),
            png_b64,
            limit,
        }
    }

    fn recorded_calls(&self) -> Vec<(String, AgentRequest)> {
        self.agent_calls.lock().unwrap().clone()
    }
}

impl Backend for MockBackend {
    fn list_machines(&self) -> Result<Vec<BackendMachine>> {
        Ok(self.machines.lock().unwrap().values().cloned().collect())
    }

    fn list_images(&self) -> Result<Vec<ImageInfo>> {
        Ok(self.images.lock().unwrap().values().cloned().collect())
    }

    fn capacity(&self) -> Result<CapacityInfo> {
        let in_use = self
            .machines
            .lock()
            .unwrap()
            .values()
            .filter(|m| m.state.is_live())
            .count() as u32;
        Ok(CapacityInfo {
            in_use,
            other_vms: 0,
            available: self.limit.saturating_sub(in_use),
            limit: self.limit,
        })
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn configure(
        &self,
        _: &Name,
        patch: sheprd_machine_host::Patch,
    ) -> Result<sheprd_machine_host::Settings> {
        Ok(patch.apply(sheprd_machine_host::Settings::default()))
    }

    fn start(&self, name: &Name) -> Result<MachineState> {
        let mut map = self.machines.lock().unwrap();
        let machine = map
            .get_mut(name.as_str())
            .ok_or_else(|| Error::NotFound(name.as_str().into()))?;
        machine.state = MachineState::Running;
        machine.saved = false;
        Ok(machine.state.clone())
    }

    fn suspend(&self, name: &Name) -> Result<MachineState> {
        let mut map = self.machines.lock().unwrap();
        let machine = map
            .get_mut(name.as_str())
            .ok_or_else(|| Error::NotFound(name.as_str().into()))?;
        machine.state = MachineState::Stopped;
        machine.saved = true;
        Ok(machine.state.clone())
    }

    fn stop(&self, name: &Name, _force: bool) -> Result<MachineState> {
        let mut map = self.machines.lock().unwrap();
        let machine = map
            .get_mut(name.as_str())
            .ok_or_else(|| Error::NotFound(name.as_str().into()))?;
        machine.state = MachineState::Stopped;
        Ok(machine.state.clone())
    }

    fn create_from_image(&self, name: &Name, image: &Name) -> Result<()> {
        if !self.images.lock().unwrap().contains_key(image.as_str()) {
            return Err(Error::NotFound(image.as_str().into()));
        }
        let machine = BackendMachine {
            name: name.as_str().into(),
            guest_os: GuestOs::Macos,
            state: MachineState::Stopped,
            saved: false,
            ready: true,
            disk_bytes: 15_000_000_000,
        };
        self.machines
            .lock()
            .unwrap()
            .insert(name.as_str().into(), machine);
        Ok(())
    }

    fn delete_machine(&self, name: &Name) -> Result<()> {
        self.machines.lock().unwrap().remove(name.as_str());
        Ok(())
    }

    fn save_image(&self, name: &Name, image: &Name) -> Result<ImageInfo> {
        if !self.machines.lock().unwrap().contains_key(name.as_str()) {
            return Err(Error::NotFound(name.as_str().into()));
        }
        let info = ImageInfo {
            name: image.as_str().into(),
            guest_os: GuestOs::Macos,
            disk_bytes: 15_000_000_000,
        };
        self.images
            .lock()
            .unwrap()
            .insert(image.as_str().into(), info.clone());
        Ok(info)
    }

    fn fork_machine(&self, source: &Name, destination: &Name) -> Result<()> {
        let mut map = self.machines.lock().unwrap();
        let mut cloned = map
            .get(source.as_str())
            .ok_or_else(|| Error::NotFound(source.as_str().into()))?
            .clone();
        cloned.name = destination.as_str().into();
        map.insert(destination.as_str().into(), cloned);
        Ok(())
    }

    fn agent_request(&self, name: &Name, request: &AgentRequest) -> Result<Value> {
        self.agent_calls
            .lock()
            .unwrap()
            .push((name.as_str().into(), request.clone()));
        let reply = match request {
            AgentRequest::Hello => json!({
                "ok": true,
                "version": 1,
                "width": 2560,
                "height": 1440,
                "scale": 2.0,
                "accessibility": true,
                "screen_recording": true
            }),
            AgentRequest::Screenshot => json!({
                "ok": true,
                "png": self.png_b64,
                "width": 2560,
                "height": 1440
            }),
            AgentRequest::Frame { since, .. } => {
                let mut payload =
                    json!({"ok":true,"hash":"stable-hash-1","width":2560,"height":1440});
                if since.is_none() {
                    let mut jpeg = Vec::new();
                    image::DynamicImage::new_rgb8(640, 360)
                        .write_to(
                            &mut std::io::Cursor::new(&mut jpeg),
                            image::ImageFormat::Jpeg,
                        )
                        .unwrap();
                    payload["jpeg"] = base64::engine::general_purpose::STANDARD
                        .encode(jpeg)
                        .into();
                }
                payload
            }
            AgentRequest::Exec { .. } => json!({
                "ok": true,
                "status": 0,
                "stdout": "hello-from-vm\n",
                "stderr": "",
                "truncated": false,
                "timed_out": false
            }),
            _ => json!({ "ok": true }),
        };
        Ok(reply)
    }
}

/// Output of a stdio session, readable once the session has ended.
struct SharedWriter(Arc<Mutex<Vec<u8>>>);
impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn stdio_mcp_claims_scales_clicks_and_releases_on_disconnect() {
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let owner = Owner::new("mcp-test", "Test Agent", OwnerKind::Agent).unwrap();
    let handler = BrokerMcpHandler::new(
        InProcessTransport::new(Arc::clone(&engine)),
        owner,
        true,
        None,
    );

    let input_lines = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-11-25", "clientInfo": { "name": "Cursor" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "vm_claim", "arguments": { "name": "dev-mac" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "vm_start", "arguments": { "name": "dev-mac" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "vm_screenshot", "arguments": { "name": "dev-mac" } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "vm_click", "arguments": { "name": "dev-mac", "x": 100, "y": 50 } }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "vm_exec", "arguments": { "name": "dev-mac", "command": ["/bin/echo", "hi"] } }
        }),
    ];
    let mut raw_input = String::new();
    for line in &input_lines {
        raw_input.push_str(&serde_json::to_string(line).unwrap());
        raw_input.push('\n');
    }

    let raw_output = Arc::new(Mutex::new(Vec::new()));
    serve_stdio(
        BufReader::new(std::io::Cursor::new(raw_input.into_bytes())),
        SharedWriter(Arc::clone(&raw_output)),
        handler,
    )
    .unwrap();

    let output_bytes = raw_output.lock().unwrap().clone();
    let responses: Vec<Value> = String::from_utf8(output_bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(responses.len(), 6);
    assert_eq!(
        responses[0]["result"]["serverInfo"]["name"],
        "sheprd-machine-broker"
    );
    assert!(!responses[1]["result"]["isError"].as_bool().unwrap_or(false));
    assert_eq!(
        responses[1]["result"]["structuredContent"]["machine"],
        "dev-mac"
    );
    assert_eq!(
        responses[3]["result"]["structuredContent"]["screen_width"],
        2560
    );
    assert_eq!(responses[3]["result"]["structuredContent"]["width"], 1280);
    assert_eq!(
        responses[3]["result"]["structuredContent"]["click_scale"],
        2.0
    );
    // Click at (100, 50) in 1280x720 screenshot scales 2x to (200, 100).
    assert_eq!(responses[4]["result"]["structuredContent"]["x"], 200);
    assert_eq!(responses[4]["result"]["structuredContent"]["y"], 100);
    assert_eq!(
        responses[5]["result"]["structuredContent"]["stdout"],
        "hello-from-vm\n"
    );

    // Verify click reached backend with scaled guest coordinates.
    let calls = engine.backend().recorded_calls();
    assert!(calls.iter().any(|(name, req)| {
        name == "dev-mac" && matches!(req, AgentRequest::Click { x: 200, y: 100, .. })
    }));

    // After serve_stdio returns, handler was dropped and lease was auto-released.
    let status = engine.handle(Request::ListMachines).unwrap();
    let sheprd_machine_broker_client::protocol::Reply::Machines { machines } = status else {
        panic!("expected machines reply");
    };
    assert!(machines[0].driver.is_none());
}

fn send_http(addr: std::net::SocketAddr, raw: &str) -> (u16, Vec<(String, String)>, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status_line = lines.next().unwrap();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            Some((k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    (status, headers, body.to_owned())
}

#[test]
fn http_mcp_enforces_bearer_auth_origin_sessions_and_teardown() {
    let dir = TempDir::new().unwrap();
    let tokens = Arc::new(TokenStore::new(dir.path().join("tokens.json")));
    let (summary, raw_token) = tokens.create("Remote Agent", OwnerKind::Agent).unwrap();

    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let handle = serve_http(
        HttpMcpConfig::loopback(0),
        Arc::clone(&engine),
        Arc::clone(&tokens),
    )
    .unwrap();
    let addr = handle.addr();

    // Health works without auth.
    let (status, _, body) = send_http(addr, "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status, 200);
    assert!(body.contains("\"host_control\":\"impossible\""));

    // Missing Bearer token -> 401.
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-11-25" }
    })
    .to_string();
    let (status, _, _) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{init_body}",
            init_body.len()
        ),
    );
    assert_eq!(status, 401);

    // Non-loopback Origin -> 403.
    let (status, _, _) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {raw_token}\r\nContent-Length: {}\r\n\r\n{init_body}",
            init_body.len()
        ),
    );
    assert_eq!(status, 403);

    // Non-loopback Host (DNS rebinding) -> 403.
    let (status, _, _) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: evil.example:7475\r\nAuthorization: Bearer {raw_token}\r\nContent-Length: {}\r\n\r\n{init_body}",
            init_body.len()
        ),
    );
    assert_eq!(status, 403);

    // Valid initialize returns Mcp-Session-Id.
    let (status, headers, body) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {raw_token}\r\nContent-Length: {}\r\n\r\n{init_body}",
            init_body.len()
        ),
    );
    assert_eq!(status, 200);
    assert!(body.contains("sheprd-machine-broker"));
    let session_id = headers
        .iter()
        .find(|(k, _)| k == "mcp-session-id")
        .map(|(_, v)| v.clone())
        .expect("Mcp-Session-Id header");
    assert_eq!(handle.active_sessions(), 1);

    // Claim a disposable image clone over HTTP MCP.
    let claim_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "vm_claim", "arguments": { "image": "macos-base", "name_prefix": "ci" } }
    })
    .to_string();
    let (status, _, body) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {raw_token}\r\nMcp-Session-Id: {session_id}\r\nContent-Length: {}\r\n\r\n{claim_body}",
            claim_body.len()
        ),
    );
    assert_eq!(status, 200);
    let reply: Value = serde_json::from_str(&body).unwrap();
    let clone_name = reply["result"]["structuredContent"]["machine"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(clone_name.starts_with("ci-"));

    let mut watch = parity::watch(addr, &raw_token, &session_id, &clone_name);

    // Revoking the token triggers background reaping and deletes the disposable clone
    // without requiring any further HTTP traffic.
    assert!(tokens.revoke(&summary.id).unwrap());
    let mut rest = Vec::new();
    watch.read_to_end(&mut rest).unwrap();
    assert!(rest.ends_with(b"--sheprd-frame--\r\n"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let list = engine.handle(Request::ListMachines).unwrap();
        let sheprd_machine_broker_client::protocol::Reply::Machines { machines } = list else {
            panic!("expected machines");
        };
        if handle.active_sessions() == 0 && !machines.iter().any(|m| m.name == clone_name) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "reaper did not prune revoked session and delete clone"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // Subsequent call with revoked token returns 401.
    let (status, _, _) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {raw_token}\r\nMcp-Session-Id: {session_id}\r\nContent-Length: {}\r\n\r\n{claim_body}",
            claim_body.len()
        ),
    );
    assert_eq!(status, 401);
    handle.shutdown();
}

#[test]
fn http_mcp_rejects_non_loopback_and_enforces_total_request_deadline() {
    let dir = TempDir::new().unwrap();
    let tokens = Arc::new(TokenStore::new(dir.path().join("tokens.json")));
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));

    // Non-loopback bind is always refused so bearer tokens never leave loopback in cleartext.
    let non_loopback = HttpMcpConfig {
        bind: std::net::SocketAddr::from(([0, 0, 0, 0], 0)),
        ..HttpMcpConfig::loopback(0)
    };
    assert!(serve_http(non_loopback, Arc::clone(&engine), Arc::clone(&tokens)).is_err());

    // Slow trickle client sending 1 byte every 50ms must hit the 200ms total deadline.
    // Read concurrently so Winsock drains the 408 response before the server closes
    // the connection and a subsequent trickle write triggers WSAECONNRESET.
    let cfg = HttpMcpConfig {
        bind: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        request_deadline: std::time::Duration::from_millis(200),
        reap_interval: std::time::Duration::from_millis(50),
    };
    let handle = serve_http(cfg, engine, tokens).unwrap();
    let mut stream = TcpStream::connect(handle.addr()).unwrap();
    let mut reader = stream.try_clone().unwrap();
    reader
        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader_done = Arc::clone(&done);
    let reader_thread = std::thread::spawn(move || {
        let mut resp = String::new();
        let mut buf = [0u8; 512];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            resp.push_str(&String::from_utf8_lossy(&buf[..n]));
            if resp.contains("\r\n\r\n") {
                reader_done.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        reader_done.store(true, std::sync::atomic::Ordering::Release);
        resp
    });
    for byte in b"POST /mcp HTTP/1.1\r\nHost: localhost\r\n" {
        if done.load(std::sync::atomic::Ordering::Acquire) || stream.write_all(&[*byte]).is_err() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let resp = reader_thread.join().unwrap();
    assert!(
        resp.starts_with("HTTP/1.1 408"),
        "expected 408 timeout from slow trickle client, got: {resp}"
    );
    handle.shutdown();
}
