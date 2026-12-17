//! End-to-end integration test driving a real `sheprd-acp daemon` + detached
//! `sheprd-acp pty-holder` and `sheprd-acp multiplex` v3 through
//! `sheprd_daemon::client::{DaemonClient, MuxV3Client, SheprdBackend}`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    process::{Child, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use sheprd_backend::{
    Backend, Change, Changes, ClientPaneInputEvent, History, HistoryAnswer, Role, Size, Spawn,
    Terminal, TerminalBackend, WatchBackend,
};
use sheprd_chat_protocol::ClientKind;
use sheprd_client::new_command;
use sheprd_daemon::{
    client::{CHAT_MUX_VERSION_ENV, ConnectOptions, DaemonClient, MuxV3Client, SheprdBackend},
    paths::DaemonPaths,
    protocol::{Edit, Workspace},
};
use tempfile::TempDir;

struct DaemonGuard(Child);

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_real_daemon(paths: &DaemonPaths) -> DaemonGuard {
    let bin = env!("CARGO_BIN_EXE_sheprd-acp");
    let child = new_command(bin)
        .args(["daemon", "serve", "--state-dir"])
        .arg(paths.root())
        .arg("--no-auto-continue")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sheprd-acp daemon");
    DaemonGuard(child)
}

fn short_tempdir() -> TempDir {
    tempfile::Builder::new()
        .prefix("sd")
        .tempdir_in("/tmp")
        .unwrap()
}

#[test]
fn real_daemon_local_and_multiplex_v3_roundtrip() {
    let dir = short_tempdir();
    let paths = DaemonPaths::from_root(dir.path().join("d"));
    let _daemon = spawn_real_daemon(&paths);

    // Wait for daemon socket to become ready and connect via DaemonClient.
    let deadline = Instant::now() + Duration::from_secs(5);
    let client = loop {
        match DaemonClient::connect_local(
            paths.clone(),
            ConnectOptions {
                client: ClientKind::Gui,
                auto_start: false,
                ..ConnectOptions::default()
            },
        ) {
            Ok(client) => break client,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(30)),
            Err(err) => panic!("daemon did not start in time: {err}"),
        }
    };
    client.ping().unwrap();

    let backend = SheprdBackend::new(client, 1_000);

    // 1. EditSpaces persists in SQLite and roundtrips.
    let (spaces, ver) = backend
        .spaces_edit(&[Edit::KeepWorkspace(Workspace {
            id: "ws-e2e".to_owned(),
            label: "E2E".to_owned(),
            custom: true,
            cwd: dir.path().to_string_lossy().into_owned(),
        })])
        .unwrap();
    assert_eq!(ver, 1);
    assert_eq!(spaces.workspaces().len(), 1);

    // 2. Gapless WatchBackend::watch() + real pty-holder spawn.
    let (before, mut changes) = backend.watch().unwrap();
    assert!(before.is_empty());

    let spawned = backend
        .spawn(&Spawn {
            argv: vec!["/bin/sh".to_owned()],
            cwd: Some(dir.path().to_path_buf()),
            env: Vec::new(),
            labels: Default::default(),
            name: Some("e2e-shell".to_owned()),
        })
        .unwrap();
    assert!(spawned.id.is_sheprd());
    assert_eq!(TerminalBackend::owner(&spawned.id), TerminalBackend::Sheprd);

    let batch = changes.next(Duration::from_secs(3)).unwrap();
    assert!(
        batch
            .iter()
            .any(|c| matches!(c, Change::Upsert(info) if info.id == spawned.id)),
        "expected Upsert event for spawned terminal, got {batch:?}"
    );

    // 3. Attach via SheprdTerminal, run echo marker, observe surface + history.
    let mut term = backend
        .attach(&spawned.id, Size::new(80, 24).unwrap(), Role::Active)
        .unwrap();
    term.input(&ClientPaneInputEvent::TextCommit(
        "echo SHEPRD_PR6_E2E_OK\r".to_owned(),
    ))
    .unwrap();

    let mut saw_marker = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let _ = term.next(Duration::from_millis(100)).unwrap();
        if let HistoryAnswer::Text(text) = term.history(&History::Text).unwrap()
            && text.contains("SHEPRD_PR6_E2E_OK")
        {
            saw_marker = true;
            break;
        }
    }
    assert!(
        saw_marker,
        "expected shell output marker in emulator history"
    );
    drop(term);

    // 4. Connect to the SAME daemon via `sheprd-acp multiplex` v3 (`SHEPRD_CHAT_MUX_VERSION=3`).
    let mut mux_cmd = new_command(env!("CARGO_BIN_EXE_sheprd-acp"));
    mux_cmd
        .arg("multiplex")
        .env(CHAT_MUX_VERSION_ENV, "3")
        .env("SHEPRD_DAEMON_STATE_DIR", paths.root());
    let mux = Arc::new(MuxV3Client::spawn_command(mux_cmd, Duration::from_secs(5)).unwrap());
    let remote_client = DaemonClient::connect_mux_v3(Arc::clone(&mux), ClientKind::Cli).unwrap();
    let remote_backend = SheprdBackend::new(remote_client, 1_000);

    let remote_terms = remote_backend.terminals().unwrap();
    assert!(
        remote_terms.iter().any(|t| t.id == spawned.id),
        "multiplex v3 should see the live terminal"
    );
    let (remote_spaces, remote_ver) = remote_backend.spaces_get().unwrap();
    assert_eq!(remote_ver, 1);
    assert_eq!(remote_spaces.workspaces().len(), 1);

    // Attach over multiplex v3 dynamic StreamKind::Terminal and read scrollback/output!
    let mut remote_term = remote_backend
        .attach(&spawned.id, Size::new(80, 24).unwrap(), Role::Observer)
        .unwrap();
    let mut saw_remote_marker = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let _ = remote_term.next(Duration::from_millis(100)).unwrap();
        if let HistoryAnswer::Text(text) = remote_term.history(&History::Text).unwrap()
            && text.contains("SHEPRD_PR6_E2E_OK")
        {
            saw_remote_marker = true;
            break;
        }
    }
    assert!(
        saw_remote_marker,
        "multiplex v3 observer should replay sanitized scrollback containing marker"
    );
    drop(remote_term);

    // 5. Kill via remote_backend and observe local watch Change::Removed!
    remote_backend.kill(&spawned.id).unwrap();
    let removed = changes.next(Duration::from_secs(3)).unwrap();
    assert!(
        removed
            .iter()
            .any(|c| matches!(c, Change::Removed(id) if id == &spawned.id)),
        "expected Removed event after remote kill, got {removed:?}"
    );
    mux.shutdown();
}
