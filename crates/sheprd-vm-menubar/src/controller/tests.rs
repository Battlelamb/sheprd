#![allow(clippy::unwrap_used, clippy::expect_used)]

mod manage;

use super::{ControllerConfig, MenuController};
use crate::{
    model::{BrokerSnapshot, MenuAction},
    prefs::Pref,
};
use sheprd_machine_broker::{Backend, BackendMachine, Error, Result, install::Install};
use sheprd_machine_broker_client::{
    agent::Request as AgentRequest,
    protocol::{CapacityInfo, GuestOs, ImageInfo, MachineState},
};
use sheprd_machine_host::Name;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

/// A host with no machines, so the embedded broker never reaches this Mac's
/// VM service or machine store. It keeps the Linux installs it is asked to
/// run, so a test plays the installer.
#[derive(Clone, Default)]
struct EmptyBackend {
    installs: Arc<Mutex<Vec<Arc<Install>>>>,
    /// Stopped machines whose start waits until the test drops its guard.
    machines: Vec<&'static str>,
    starting: Arc<Mutex<()>>,
}

impl Backend for EmptyBackend {
    fn list_machines(&self) -> Result<Vec<BackendMachine>> {
        Ok(self
            .machines
            .iter()
            .map(|name| BackendMachine {
                name: (*name).to_owned(),
                guest_os: GuestOs::Macos,
                state: MachineState::Stopped,
                saved: false,
                ready: false,
                disk_bytes: 0,
            })
            .collect())
    }

    fn list_images(&self) -> Result<Vec<ImageInfo>> {
        Ok(Vec::new())
    }

    fn capacity(&self) -> Result<CapacityInfo> {
        Ok(CapacityInfo::new(0, 0, 2))
    }

    fn create_from_image(&self, _name: &Name, _image: &Name) -> Result<()> {
        Err(unsupported())
    }

    fn fork_machine(&self, _source: &Name, _name: &Name) -> Result<()> {
        Err(unsupported())
    }

    fn delete_machine(&self, _name: &Name) -> Result<()> {
        Err(unsupported())
    }

    fn save_image(&self, _machine: &Name, _image: &Name) -> Result<ImageInfo> {
        Err(unsupported())
    }

    fn start(&self, _name: &Name) -> Result<MachineState> {
        let _held = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
        Err(unsupported())
    }

    fn suspend(&self, _name: &Name) -> Result<MachineState> {
        Err(unsupported())
    }

    fn stop(&self, _name: &Name, _force: bool) -> Result<MachineState> {
        Err(unsupported())
    }

    fn agent_request(&self, _name: &Name, _request: &AgentRequest) -> Result<serde_json::Value> {
        Err(unsupported())
    }

    fn begin_linux_install(&self, install: Arc<Install>) -> Result<()> {
        self.installs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(install);
        Ok(())
    }

    fn begin_macos_install(&self, install: Arc<Install>) -> Result<()> {
        self.begin_linux_install(install)
    }
}

fn unsupported() -> Error {
    Error::Unsupported("no machines in tests".into())
}

#[test]
fn controller_embeds_broker_mints_tokens_and_runs_emergency_disconnect() {
    let dir = TempDir::new().unwrap();
    let config = ControllerConfig {
        socket_path: dir.path().join("broker.sock"),
        tokens_path: dir.path().join("tokens.json"),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        embed_broker_if_offline: true,
        mcp_http_bind: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
        login: None,
    };

    let controller = MenuController::start_with_backend(config, EmptyBackend::default);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = controller.snapshot();
        if snap.connected && snap.mcp_http_url.is_some() {
            assert!(snap.embedded_broker);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "embedded broker did not come online: {snap:?}"
        );
        thread::sleep(Duration::from_millis(25));
    }

    // Connect an agent, which copies its setup with a new key.
    controller.dispatch(MenuAction::ConnectAgent("Codex".into()));
    let setup = loop {
        if let Some(text) = controller.take_clipboard() {
            break text;
        }
        assert!(Instant::now() < deadline, "setup not copied to clipboard");
        thread::sleep(Duration::from_millis(25));
    };
    assert!(setup.contains("Bearer shvm_"));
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
                .is_some_and(|n| n.contains("disconnected"))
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
fn keys_that_cannot_be_removed_close_the_door_and_are_not_called_gone() {
    let dir = TempDir::new().unwrap();
    let tokens_path = dir.path().join("tokens.json");
    let start = || {
        let config = ControllerConfig {
            socket_path: dir.path().join("broker.sock"),
            tokens_path: tokens_path.clone(),
            broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
            embed_broker_if_offline: true,
            mcp_http_bind: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
            login: None,
        };
        MenuController::start_with_backend(config, EmptyBackend::default)
    };
    let controller = start();
    wait_for(&controller, "listener", |snap| snap.mcp_http_url.is_some());
    controller.dispatch(MenuAction::ConnectAgent("Old".into()));
    wait_for(&controller, "a key", |snap| snap.active_tokens == 1);
    let with_key = std::fs::read(&tokens_path).unwrap();

    std::fs::write(&tokens_path, b"not json").unwrap();
    controller.dispatch(MenuAction::EmergencyDisconnect);
    wait_for(&controller, "refusal", |snap| {
        snap.last_error
            .as_deref()
            .is_some_and(|error| error.contains("keys could not be removed"))
            && snap.mcp_http_url.is_none()
    });
    let snap = controller.snapshot();
    assert_eq!(snap.notice, None);
    assert!(!snap.prefs.connections, "a restart would let them in");

    // Nor does connecting another agent open the door again.
    controller.dispatch(MenuAction::ConnectAgent("Codex".into()));
    wait_for(&controller, "still closed", |snap| {
        snap.last_error
            .as_deref()
            .is_some_and(|error| error.contains("stay off"))
    });
    let snap = controller.snapshot();
    assert!(snap.mcp_http_url.is_none() && !snap.prefs.connections);

    // Nor does the switch, before or after a restart.
    let refused = |controller: &MenuController| {
        controller.dispatch(MenuAction::SetPref(Pref::Notify(false)));
        wait_for(controller, "a clean slate", |snap| {
            snap.last_error.is_none()
        });
        controller.dispatch(MenuAction::SetPref(Pref::Connections(true)));
        wait_for(controller, "switch refused", |snap| {
            snap.last_error
                .as_deref()
                .is_some_and(|error| error.contains("stay off"))
        });
        let snap = controller.snapshot();
        assert!(snap.mcp_http_url.is_none() && !snap.prefs.connections);
    };
    refused(&controller);
    controller.shutdown();
    let controller = start();
    wait_for(&controller, "restart", |snap| snap.connected);
    assert_eq!(controller.snapshot().mcp_http_url, None);
    refused(&controller);

    // Once the old keys can be removed they are, and only then does it open.
    std::fs::write(&tokens_path, &with_key).unwrap();
    controller.dispatch(MenuAction::SetPref(Pref::Connections(true)));
    wait_for(&controller, "open again", |snap| {
        snap.mcp_http_url.is_some() && snap.active_tokens == 0
    });
    assert!(!controller.snapshot().prefs.keys_left);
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
        login: None,
    };

    let controller = MenuController::start(config);
    controller.dispatch(MenuAction::ConnectAgent("Codex".into()));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snap = controller.snapshot();
        if snap
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("No connection for agents"))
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
    assert!(super::worker::probe_http_mcp_health(addr));
    server.join().unwrap();
}

/// Waits until `done` holds for the controller's snapshot.
fn wait_for(controller: &MenuController, what: &str, done: impl Fn(&BrokerSnapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = controller.snapshot();
        if done(&snap) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {snap:?}");
        thread::sleep(Duration::from_millis(25));
    }
}

/// The install row is the only word on a Linux install: starting one or
/// stopping it leaves no message behind once the install has ended.
#[test]
fn install_messages_end_with_the_install() {
    let dir = TempDir::new().unwrap();
    let config = ControllerConfig {
        socket_path: dir.path().join("broker.sock"),
        tokens_path: dir.path().join("tokens.json"),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        embed_broker_if_offline: true,
        mcp_http_bind: None,
        login: None,
    };
    let backend = EmptyBackend::default();
    let installs = Arc::clone(&backend.installs);
    let controller = MenuController::start_with_backend(config, move || backend.clone());
    wait_for(&controller, "broker online", |snap| snap.connected);
    let last = || {
        installs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .cloned()
            .expect("an install")
    };

    controller.dispatch(MenuAction::InstallMachine {
        macos: false,
        name: "dev".into(),
    });
    wait_for(&controller, "install row", |snap| {
        snap.install
            .as_ref()
            .is_some_and(|install| install.machine == "dev")
    });
    assert_eq!(controller.snapshot().notice, None);
    last().finish(Ok(()));
    wait_for(&controller, "made", |snap| snap.install.is_none());
    assert_eq!(controller.snapshot().notice, None);

    controller.dispatch(MenuAction::InstallMachine {
        macos: true,
        name: "qa".into(),
    });
    wait_for(&controller, "second install row", |snap| {
        snap.install.is_some()
    });
    controller.dispatch(MenuAction::CancelInstall);
    let stopping = last();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stopping.counter.cancel.load(Ordering::Relaxed) {
        assert!(Instant::now() < deadline, "stop never reached the install");
        thread::sleep(Duration::from_millis(25));
    }
    stopping.finish(Err("Stopped".into()));
    wait_for(&controller, "stopped", |snap| {
        snap.install
            .as_ref()
            .is_some_and(|install| !install.running())
    });
    assert_eq!(controller.snapshot().notice, None);
    assert_eq!(controller.snapshot().last_error, None);
}

fn config(dir: &TempDir) -> ControllerConfig {
    ControllerConfig {
        socket_path: dir.path().join("broker.sock"),
        tokens_path: dir.path().join("tokens.json"),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        embed_broker_if_offline: true,
        mcp_http_bind: None,
        login: None,
    }
}

/// A machine may take a minute to start. The others stay usable meanwhile,
/// and its own button settles only once it is over.
#[test]
fn a_slow_start_holds_up_nothing_else() {
    let dir = TempDir::new().unwrap();
    let backend = EmptyBackend {
        machines: vec!["slow", "other"],
        ..EmptyBackend::default()
    };
    let gate = Arc::clone(&backend.starting);
    let controller = MenuController::start_with_backend(config(&dir), move || backend.clone());
    wait_for(&controller, "broker online", |snap| snap.connected);

    let held = gate.lock().unwrap_or_else(PoisonError::into_inner);
    let start = controller.dispatch(MenuAction::StartVm("slow".into()));
    let take = controller.dispatch(MenuAction::TakeOverVm("other".into()));
    wait_for(&controller, "the other machine", |snap| {
        snap.human_leases.contains("other")
    });
    wait_for(&controller, "its ticket", |_| controller.is_done(take));
    assert!(!controller.is_done(start));

    drop(held);
    wait_for(&controller, "the start", |_| controller.is_done(start));
    let said = controller.feedback().unwrap();
    assert!(
        said.failed && said.text.contains("no machines in tests"),
        "{said:?}"
    );
}

#[test]
fn history_is_read_only_while_a_window_shows_it() {
    let dir = TempDir::new().unwrap();
    let backend = EmptyBackend {
        machines: vec!["dev"],
        ..EmptyBackend::default()
    };
    let controller = MenuController::start_with_backend(config(&dir), move || backend.clone());
    wait_for(&controller, "broker online", |snap| snap.connected);
    let take = controller.dispatch(MenuAction::TakeOverVm("dev".into()));
    wait_for(&controller, "its ticket", |_| controller.is_done(take));
    assert!(controller.history().is_none());

    controller.watch_history(true);
    wait_for(&controller, "the turn", |_| {
        controller.history().is_some_and(|history| {
            history
                .turns
                .iter()
                .any(|turn| turn.machine == "dev" && turn.ended_ms.is_none())
        })
    });
}
