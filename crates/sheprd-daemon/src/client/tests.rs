use std::{
    collections::BTreeMap,
    io::{BufReader, BufWriter},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use sheprd_backend::{
    AgentStatus, Backend, Change, Changes, ClientKeyCode, ClientKeyKind, ClientPaneInputEvent,
    History, HistoryAnswer, Role, RunState as BackendRunState, Size, Spawn, SurfaceUpdate,
    Terminal, TerminalBackend, TerminalId, WatchBackend,
};
use sheprd_chat_protocol::{ClientKind, EndpointId};
use sheprd_client::private_endpoint::Listener;
use sheprd_session::{
    WORKSPACE_LABEL,
    spaces::{Edit, Spaces, Workspace},
};
use tempfile::TempDir;

use super::{
    ConnectOptions, DaemonClient, SheprdBackend, chat_run_state_to_agent_status,
    record_to_terminal_info,
};
use crate::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, read_from_daemon, write_hello, write_to_daemon,
    },
    paths::DaemonPaths,
    protocol::{
        BootPolicy, ClientFrame, Event, EventKind, Op, REVISION, Reply, ReplyBody, RpcError,
        RpcErrorCode, RunState, ServerFrame, StateSnapshot, TerminalRecord, VERSION, Welcome,
        read_frame, write_frame,
    },
};

struct FakeHolder {
    received: Arc<Mutex<Vec<DaemonToHolder>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl Drop for FakeHolder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn spawn_fake_holder(
    socket_path: PathBuf,
    terminal_id: TerminalId,
    boot_id: BootId,
    initial_scrollback: Vec<u8>,
) -> FakeHolder {
    let listener = Listener::bind(&socket_path).unwrap();
    let received = Arc::new(Mutex::new(Vec::new()));
    let received_bg = Arc::clone(&received);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);

    let join = thread::spawn(move || {
        let Ok(conn) = listener.accept() else {
            return;
        };
        let Ok((reader, writer, closer)) = conn.split() else {
            return;
        };
        let mut reader = BufReader::new(reader);
        let mut writer = BufWriter::new(writer);

        let hello = HolderHello {
            terminal_id,
            boot_id,
            pid: 4242,
            cols: 80,
            rows: 24,
            cwd: "/tmp".to_owned(),
            ring_seq: initial_scrollback.len() as u64,
        };
        let _ = write_hello(&mut writer, &hello);
        // Simulate live output racing ahead of ReadScrollback (already present
        // in initial_scrollback); the client must discard it and not duplicate.
        if !initial_scrollback.is_empty() {
            let _ = write_to_daemon(
                &mut writer,
                &HolderToDaemon::Output {
                    seq: initial_scrollback.len() as u64,
                    bytes: initial_scrollback.clone(),
                },
            );
        }

        let mut seq = initial_scrollback.len() as u64;
        while !stop_bg.load(Ordering::Acquire) {
            match read_from_daemon(&mut reader) {
                Ok(Some(cmd)) => {
                    received_bg.lock().unwrap().push(cmd.clone());
                    match cmd {
                        DaemonToHolder::ReadScrollback { .. } => {
                            let _ = write_to_daemon(
                                &mut writer,
                                &HolderToDaemon::ScrollbackChunk {
                                    offset: 0,
                                    bytes: initial_scrollback.clone(),
                                    eof: true,
                                },
                            );
                        }
                        DaemonToHolder::Input { bytes } => {
                            if bytes == b"exit\r" || bytes == b"exit" {
                                let _ = write_to_daemon(
                                    &mut writer,
                                    &HolderToDaemon::Exited {
                                        code: Some(0),
                                        signal: None,
                                    },
                                );
                                break;
                            }
                            seq += bytes.len() as u64;
                            let _ = write_to_daemon(
                                &mut writer,
                                &HolderToDaemon::Output { seq, bytes },
                            );
                        }
                        DaemonToHolder::Resize { .. }
                        | DaemonToHolder::Signal { .. }
                        | DaemonToHolder::Shutdown { .. } => {}
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        closer.close();
    });

    FakeHolder {
        received,
        stop,
        join: Some(join),
    }
}

struct FakeDaemon {
    paths: DaemonPaths,
    holders: Arc<Mutex<Vec<FakeHolder>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(socket_path) = self.paths.daemon_socket_path() {
            let _ = sheprd_client::private_endpoint::Connection::connect(
                &socket_path,
                Duration::from_millis(50),
            );
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn spawn_fake_daemon(paths: DaemonPaths, initial_scrollback: Vec<u8>) -> FakeDaemon {
    paths.ensure_layout().unwrap();
    let listener = Listener::bind(&paths.daemon_socket_path().unwrap()).unwrap();
    let boot_id = BootId::new("boot-client-test").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let paths_bg = paths.clone();
    let holders = Arc::new(Mutex::new(Vec::new()));
    let holders_bg = Arc::clone(&holders);

    let state = Arc::new(Mutex::new((
        Spaces::default(),
        0u64,
        Vec::<TerminalRecord>::new(),
    )));
    let seq = Arc::new(AtomicU64::new(0));
    let event_sinks: Arc<Mutex<Vec<crossbeam_channel::Sender<Event>>>> =
        Arc::new(Mutex::new(Vec::new()));

    let join = thread::spawn(move || {
        while !stop_bg.load(Ordering::Acquire) {
            let Ok(conn) = listener.accept() else {
                break;
            };
            if stop_bg.load(Ordering::Acquire) {
                break;
            }
            let boot_id = boot_id.clone();
            let paths = paths_bg.clone();
            let state = Arc::clone(&state);
            let seq = Arc::clone(&seq);
            let holders = Arc::clone(&holders_bg);
            let event_sinks = Arc::clone(&event_sinks);
            let scrollback = initial_scrollback.clone();

            thread::spawn(move || {
                let Ok((reader, writer, closer)) = conn.split() else {
                    return;
                };
                let mut reader = BufReader::new(reader);
                let writer = Arc::new(Mutex::new(BufWriter::new(writer)));
                let Ok(Some(ClientFrame::Hello(_))) = read_frame(&mut reader) else {
                    return;
                };
                let (ev_tx, ev_rx) = crossbeam_channel::bounded::<Event>(64);
                event_sinks.lock().unwrap().push(ev_tx);

                let welcome = ServerFrame::Welcome(Welcome {
                    version: VERSION,
                    revision: REVISION,
                    boot_id: boot_id.clone(),
                    daemon_version: "0.1.0-test".to_owned(),
                    seq: seq.load(Ordering::Acquire),
                });
                {
                    let mut w = writer.lock().unwrap();
                    let _ = write_frame(&mut *w, &welcome);
                }

                let ev_writer = Arc::clone(&writer);
                let ev_thread = thread::spawn(move || {
                    for event in ev_rx {
                        let mut w = ev_writer.lock().unwrap();
                        if write_frame(&mut *w, &ServerFrame::Event(event)).is_err() {
                            break;
                        }
                    }
                });

                let broadcast = |event: Event| {
                    let sinks = event_sinks.lock().unwrap();
                    for sink in sinks.iter() {
                        let _ = sink.try_send(event.clone());
                    }
                };

                while let Ok(Some(ClientFrame::Request(req))) = read_frame(&mut reader) {
                    let result = match req.op {
                        Op::Ping => Ok(ReplyBody::Pong),
                        Op::ListState => {
                            let guard = state.lock().unwrap();
                            Ok(ReplyBody::State(Box::new(StateSnapshot {
                                seq: seq.load(Ordering::Acquire),
                                boot_id: boot_id.clone(),
                                spaces_version: guard.1,
                                spaces: guard.0.clone(),
                                terminals: guard.2.clone(),
                                chats: Vec::new(),
                            })))
                        }
                        Op::EditSpaces { edits } => {
                            let mut guard = state.lock().unwrap();
                            let mut next = guard.0.clone();
                            let mut err = None;
                            for edit in edits {
                                if let Err(e) = next.apply(edit) {
                                    err = Some(e);
                                    break;
                                }
                            }
                            if let Some(e) = err {
                                Err(RpcError::new(RpcErrorCode::SpacesRejected, e.to_string()))
                            } else {
                                guard.0 = next.clone();
                                guard.1 += 1;
                                let version = guard.1;
                                let s = seq.fetch_add(1, Ordering::AcqRel) + 1;
                                broadcast(Event {
                                    seq: s,
                                    kind: EventKind::SpacesUpdated {
                                        version,
                                        spaces: Box::new(next.clone()),
                                    },
                                });
                                Ok(ReplyBody::Spaces {
                                    version,
                                    spaces: Box::new(next),
                                })
                            }
                        }
                        Op::SpawnTerminal {
                            workspace_id,
                            cwd,
                            argv,
                            env,
                            cols,
                            rows,
                            boot_policy,
                            label,
                            labels,
                        } => {
                            let id = TerminalId::new(format!(
                                "sheprd-{}",
                                uuid::Uuid::new_v4().simple()
                            ))
                            .unwrap();
                            let sock = paths.pty_socket_path(&id).unwrap();
                            let holder = spawn_fake_holder(
                                sock,
                                id.clone(),
                                boot_id.clone(),
                                scrollback.clone(),
                            );
                            holders.lock().unwrap().push(holder);
                            let record = TerminalRecord {
                                id,
                                workspace_id,
                                label,
                                labels,
                                cwd,
                                argv,
                                env,
                                cols,
                                rows,
                                title: Some("shell".to_owned()),
                                foreground: None,
                                reporter: None,
                                osc7577: None,
                                boot_policy,
                                run_state: RunState::Running,
                                last_boot_id: Some(boot_id.clone()),
                                holder_pid: Some(4242),
                                exit_code: None,
                                updated_at: 1000,
                                closed: false,
                            };
                            state.lock().unwrap().2.push(record.clone());
                            let s = seq.fetch_add(1, Ordering::AcqRel) + 1;
                            broadcast(Event {
                                seq: s,
                                kind: EventKind::TerminalUpserted(Box::new(record.clone())),
                            });
                            Ok(ReplyBody::Terminal(Box::new(record)))
                        }
                        Op::ResizeTerminal { id, cols, rows } => {
                            let mut guard = state.lock().unwrap();
                            if let Some(rec) = guard.2.iter_mut().find(|t| t.id == id) {
                                rec.cols = cols;
                                rec.rows = rows;
                                let cloned = rec.clone();
                                drop(guard);
                                let s = seq.fetch_add(1, Ordering::AcqRel) + 1;
                                broadcast(Event {
                                    seq: s,
                                    kind: EventKind::TerminalUpserted(Box::new(cloned.clone())),
                                });
                                Ok(ReplyBody::Terminal(Box::new(cloned)))
                            } else {
                                Err(RpcError::new(RpcErrorCode::NotFound, "missing"))
                            }
                        }
                        Op::KillTerminal { id } => {
                            let mut guard = state.lock().unwrap();
                            let before = guard.2.len();
                            guard.2.retain(|t| t.id != id);
                            if guard.2.len() == before {
                                Err(RpcError::new(RpcErrorCode::NotFound, "missing"))
                            } else {
                                let s = seq.fetch_add(1, Ordering::AcqRel) + 1;
                                broadcast(Event {
                                    seq: s,
                                    kind: EventKind::TerminalRemoved { id },
                                });
                                Ok(ReplyBody::Ok)
                            }
                        }
                        _ => Err(RpcError::new(RpcErrorCode::Unsupported, "unused in test")),
                    };
                    let reply = Reply {
                        id: req.id,
                        seq: seq.load(Ordering::Acquire),
                        result,
                    };
                    let mut w = writer.lock().unwrap();
                    if write_frame(&mut *w, &ServerFrame::Reply(reply)).is_err() {
                        break;
                    }
                }
                closer.close();
                let _ = ev_thread.join();
            });
        }
    });

    FakeDaemon {
        paths,
        holders,
        stop,
        join: Some(join),
    }
}

fn short_tempdir() -> TempDir {
    #[cfg(unix)]
    {
        tempfile::Builder::new()
            .prefix("sd")
            .tempdir_in("/tmp")
            .unwrap()
    }
    #[cfg(not(unix))]
    {
        tempfile::tempdir().unwrap()
    }
}

#[test]
fn sheprd_backend_lifecycle_watch_terminal_and_spaces() {
    let dir = short_tempdir();
    let paths = DaemonPaths::from_root(dir.path().join("daemon"));
    let daemon = spawn_fake_daemon(paths.clone(), b"restored line\r\n".to_vec());

    let client = DaemonClient::connect_local(
        paths,
        ConnectOptions {
            client: ClientKind::Gui,
            auto_start: false,
            ..ConnectOptions::default()
        },
    )
    .unwrap();
    assert!(client.is_connected());
    client.ping().unwrap();

    let backend = SheprdBackend::new(client, 1_000);

    // 1. Shared Spaces read & edit.
    let (spaces, version) = backend.spaces_get().unwrap();
    assert_eq!(version, 0);
    assert!(spaces.workspaces().is_empty());

    let (updated_spaces, new_version) = backend
        .spaces_edit(&[Edit::KeepWorkspace(Workspace {
            id: "ws-1".to_owned(),
            label: "Demo".to_owned(),
            custom: true,
            cwd: "/tmp/demo".to_owned(),
        })])
        .unwrap();
    assert_eq!(new_version, 1);
    assert_eq!(updated_spaces.workspaces().len(), 1);
    assert_eq!(updated_spaces.workspaces()[0].id, "ws-1");

    // 2. Gapless WatchBackend::watch() before spawn.
    let (initial_terminals, mut changes) = backend.watch().unwrap();
    assert!(initial_terminals.is_empty());

    // 3. Spawn terminal with workspace + custom tracking labels.
    let mut labels = BTreeMap::new();
    labels.insert(WORKSPACE_LABEL.to_owned(), "ws-1".to_owned());
    labels.insert("sheprd.archive".to_owned(), "/tmp/wt".to_owned());
    let spawned = backend
        .spawn(&Spawn {
            argv: Vec::new(),
            cwd: Some(PathBuf::from("/tmp/demo")),
            env: Vec::new(),
            labels,
            name: Some("main".to_owned()),
        })
        .unwrap();
    assert!(spawned.id.is_sheprd());
    assert_eq!(TerminalBackend::owner(&spawned.id), TerminalBackend::Sheprd);
    assert_eq!(
        spawned.labels.get(WORKSPACE_LABEL).map(String::as_str),
        Some("ws-1")
    );
    assert_eq!(
        spawned.labels.get("sheprd.archive").map(String::as_str),
        Some("/tmp/wt")
    );
    assert_eq!(spawned.name.as_deref(), Some("main"));

    let watch_batch = changes.next(Duration::from_secs(2)).unwrap();
    assert!(watch_batch.iter().any(|change| matches!(
        change,
        Change::Upsert(info) if info.id == spawned.id
    )));

    // 4. Attach, receive initial scrollback, send input, resize + cell_pixels, history, exit.
    let size = Size::new(80, 24).unwrap();
    let mut terminal = backend.attach(&spawned.id, size, Role::Active).unwrap();

    // Waker should wake next() immediately.
    let waker = terminal.waker().expect("SheprdTerminal exposes a waker");
    let wake_start = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        waker();
    });
    let _ = terminal.next(Duration::from_secs(2)).unwrap();
    assert!(wake_start.elapsed() < Duration::from_secs(1));

    // Send input and verify echo renders into surface updates.
    terminal
        .input(&ClientPaneInputEvent::TextCommit("hello".to_owned()))
        .unwrap();
    terminal.resize(Size::new(100, 30).unwrap()).unwrap();
    terminal.cell_pixels(8, 16).unwrap();

    let mut saw_surface = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let updates = terminal.next(Duration::from_millis(100)).unwrap();
        if updates
            .iter()
            .any(|u| matches!(u, SurfaceUpdate::Frame(_) | SurfaceUpdate::Rows { .. }))
        {
            saw_surface = true;
            break;
        }
    }
    assert!(
        saw_surface,
        "expected surface update after scrollback/input"
    );

    // History text query returns sanitized scrollback (once, not duplicated
    // by the pre-scrollback live Output frame) + echoed input.
    let answer = terminal.history(&History::Text).unwrap();
    match answer {
        HistoryAnswer::Text(text) => {
            assert_eq!(
                text.matches("restored line").count(),
                1,
                "pre-scrollback live output must not duplicate replay: {text:?}"
            );
        }
        other => panic!("expected HistoryAnswer::Text, got {other:?}"),
    }

    // Active resize must keep daemon's persisted TerminalRecord size current for mirrors.
    let listed = backend.client().list_state().unwrap();
    let rec = listed
        .terminals
        .iter()
        .find(|t| t.id == spawned.id)
        .unwrap();
    assert_eq!((rec.cols, rec.rows), (100, 30));

    // Wait for holder thread to receive Resize with computed pixel dimensions (100*8=800, 30*16=480).
    let mut saw_pixel_resize = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let holder_cmds = daemon.holders.lock().unwrap()[0]
            .received
            .lock()
            .unwrap()
            .clone();
        if holder_cmds.iter().any(|cmd| {
            matches!(
                cmd,
                DaemonToHolder::Resize {
                    cols: 100,
                    rows: 30,
                    pixel_w: 800,
                    pixel_h: 480
                }
            )
        }) {
            saw_pixel_resize = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_pixel_resize,
        "expected holder to receive pixel-aware Resize(100x30, 800x480)"
    );

    // Trigger exit via fake holder ("exit").
    terminal
        .input(&ClientPaneInputEvent::TextCommit("exit".to_owned()))
        .unwrap();
    let mut saw_exit = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let updates = terminal.next(Duration::from_millis(100)).unwrap();
        if updates.iter().any(|u| matches!(u, SurfaceUpdate::Ended(_))) {
            saw_exit = true;
            break;
        }
    }
    assert!(saw_exit, "expected SurfaceUpdate::Ended");

    // 5. Kill terminal and verify WatchBackend emits Change::Removed
    // (preceded by the resize Upsert event emitted when terminal.resize() ran).
    backend.kill(&spawned.id).unwrap();
    let mut saw_removed = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let batch = changes.next(Duration::from_millis(200)).unwrap();
        if batch
            .iter()
            .any(|change| matches!(change, Change::Removed(id) if id == &spawned.id))
        {
            saw_removed = true;
            break;
        }
    }
    assert!(saw_removed, "expected Change::Removed for killed terminal");
    assert!(backend.terminals().unwrap().is_empty());

    // Keep unused imports clean in test.
    let _ = ClientKeyCode::Enter;
    let _ = ClientKeyKind::Press;
    let _ = EndpointId::random();
}

#[test]
fn terminal_and_chat_run_state_mappings() {
    let mut rec = TerminalRecord {
        id: TerminalId::new("sheprd-abc123").unwrap(),
        workspace_id: Some("ws-9".to_owned()),
        label: Some("dev".to_owned()),
        labels: BTreeMap::from([("sheprd.archive".to_owned(), "/wt/archive".to_owned())]),
        cwd: "/repo".to_owned(),
        argv: Vec::new(),
        env: Vec::new(),
        cols: 80,
        rows: 24,
        title: Some("bash".to_owned()),
        foreground: Some(sheprd_backend::Process {
            name: "claude".to_owned(),
            argv: vec!["claude".to_owned()],
            pid: 55,
        }),
        reporter: Some("claude-code".to_owned()),
        osc7577: None,
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: None,
        holder_pid: Some(10),
        exit_code: None,
        updated_at: 0,
        closed: false,
    };

    let info = record_to_terminal_info(&rec);
    assert_eq!(info.state, BackendRunState::Running);
    assert_eq!(info.cwd, Some(PathBuf::from("/repo")));
    assert_eq!(info.name.as_deref(), Some("dev"));
    assert_eq!(info.title.as_deref(), Some("bash"));
    assert_eq!(info.reporter.as_deref(), Some("claude-code"));
    assert_eq!(
        info.foreground.as_ref().map(|p| p.name.as_str()),
        Some("claude")
    );
    assert_eq!(
        info.labels.get(WORKSPACE_LABEL).map(String::as_str),
        Some("ws-9")
    );
    assert_eq!(
        info.labels.get("sheprd.archive").map(String::as_str),
        Some("/wt/archive")
    );

    rec.run_state = RunState::Exited;
    rec.exit_code = Some(7);
    assert_eq!(
        record_to_terminal_info(&rec).state,
        BackendRunState::Exited(sheprd_backend::Exit { code: Some(7) })
    );

    rec.run_state = RunState::Crashed;
    assert_eq!(record_to_terminal_info(&rec).state, BackendRunState::Lost);

    assert_eq!(
        chat_run_state_to_agent_status(RunState::Working),
        AgentStatus::Working
    );
    assert_eq!(
        chat_run_state_to_agent_status(RunState::Blocked),
        AgentStatus::Blocked
    );
    assert_eq!(
        chat_run_state_to_agent_status(RunState::Idle),
        AgentStatus::Idle
    );
    assert_eq!(
        chat_run_state_to_agent_status(RunState::Exited),
        AgentStatus::Done
    );
}

#[test]
fn reset_seq_preserves_newer_queued_events() {
    let dir = short_tempdir();
    let paths = DaemonPaths::from_root(dir.path().join("d"));
    let _daemon = spawn_fake_daemon(paths.clone(), Vec::new());
    let client = DaemonClient::connect_local(
        paths,
        ConnectOptions {
            client: ClientKind::Gui,
            auto_start: false,
            ..ConnectOptions::default()
        },
    )
    .unwrap();

    let (snap, mut sub) = client.subscribe().unwrap();
    assert_eq!(snap.seq, 0);

    // Emit two events: seq 1 and seq 2.
    let _ = client
        .spaces_edit(&[Edit::KeepWorkspace(Workspace {
            id: "ws-a".to_owned(),
            label: "A".to_owned(),
            custom: true,
            cwd: "/tmp/a".to_owned(),
        })])
        .unwrap();
    let _ = client
        .spaces_edit(&[Edit::KeepWorkspace(Workspace {
            id: "ws-b".to_owned(),
            label: "B".to_owned(),
            custom: true,
            cwd: "/tmp/b".to_owned(),
        })])
        .unwrap();

    // Give the reader thread a moment to enqueue both events.
    thread::sleep(Duration::from_millis(50));

    // Resetting to seq 1 must keep seq 2 in the queue rather than draining it.
    sub.reset_seq(1);
    let batch = sub.next_batch(Duration::from_secs(2)).unwrap();
    match batch {
        super::daemon_client::SubscriptionBatch::Events(events) => {
            assert!(
                events.iter().any(|ev| ev.seq == 2),
                "expected seq 2 to survive reset_seq(1), got {events:?}"
            );
            assert!(events.iter().all(|ev| ev.seq > 1));
        }
        super::daemon_client::SubscriptionBatch::Missed => panic!("unexpected Missed"),
    }
}

#[cfg(unix)]
#[test]
fn mux_v3_hello_timeout_terminates_stalled_child() {
    let mut cmd = sheprd_client::new_command("/bin/sh");
    cmd.args(["-c", "sleep 30"]);
    let started = Instant::now();
    let err = super::MuxV3Client::spawn_command(cmd, Duration::from_millis(80))
        .err()
        .expect("silent child must time out on hello");
    assert!(matches!(err, crate::Error::Mux(_)));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "hello timeout cleanup should kill and reap child promptly"
    );
}

#[test]
fn welcome_handshake_times_out_on_stalled_daemon() {
    let dir = short_tempdir();
    let paths = DaemonPaths::from_root(dir.path().join("d"));
    let socket = paths.daemon_socket_path().unwrap();
    let listener = Listener::bind(&socket).unwrap();
    let server = thread::spawn(move || {
        // Accept the connection and intentionally stay silent so the client's
        // Welcome read must time out instead of blocking indefinitely.
        if let Ok(conn) = listener.accept() {
            thread::sleep(Duration::from_millis(400));
            drop(conn);
        }
    });

    let started = Instant::now();
    let err = DaemonClient::connect_local(
        paths,
        ConnectOptions {
            client: ClientKind::Gui,
            auto_start: false,
            connect_timeout: Duration::from_millis(80),
            ..ConnectOptions::default()
        },
    )
    .err()
    .expect("silent daemon must time out during Welcome handshake");
    assert!(
        matches!(err, crate::Error::Timeout),
        "expected Timeout error, got {err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "handshake should fail promptly after connect_timeout"
    );
    let _ = server.join();
}

#[test]
fn attach_times_out_on_stalled_holder_hello() {
    let dir = short_tempdir();
    let paths = DaemonPaths::from_root(dir.path().join("d"));
    let _daemon = spawn_fake_daemon(paths.clone(), Vec::new());

    let stalled_id = TerminalId::new("sheprd-stalled").unwrap();
    let pty_socket = paths.pty_socket_path(&stalled_id).unwrap();
    let holder_listener = Listener::bind(&pty_socket).unwrap();
    let holder = thread::spawn(move || {
        // Accept the attach stream and intentionally never send HolderHello.
        if let Ok(conn) = holder_listener.accept() {
            thread::sleep(Duration::from_millis(400));
            drop(conn);
        }
    });

    let client = DaemonClient::connect_local(
        paths,
        ConnectOptions {
            client: ClientKind::Gui,
            auto_start: false,
            connect_timeout: Duration::from_millis(80),
            ..ConnectOptions::default()
        },
    )
    .unwrap();
    let backend = SheprdBackend::new(client, 100);

    let started = Instant::now();
    let err = backend
        .attach(&stalled_id, Size::new(80, 24).unwrap(), Role::Active)
        .err()
        .expect("silent holder must time out during HolderHello");
    assert!(
        matches!(err, crate::Error::Timeout),
        "expected Timeout error, got {err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "attach should fail promptly after connect_timeout"
    );
    let _ = holder.join();
}

#[test]
fn mux_v3_rejects_older_multiplex_version_cleanly() {
    use sheprd_chat_protocol::mux::{Error as MuxError, MAGIC};

    // Encode a valid Hello frame advertising multiplex v2 (as an older remote
    // `sheprd-acp` would send when it does not know `SHEPRD_CHAT_MUX_VERSION=3`).
    let mut payload = Vec::new();
    payload.extend_from_slice(&MAGIC);
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.extend_from_slice(&64u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());

    let mut frame = Vec::new();
    frame.push(1u8); // HELLO_KIND
    frame.extend_from_slice(&0u32.to_le_bytes()); // stream 0
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(&payload);

    let started = Instant::now();
    let err = super::MuxV3Client::connect_io(
        std::io::Cursor::new(frame),
        std::io::sink(),
        Duration::from_secs(2),
    )
    .err()
    .expect("multiplex v2 hello must be rejected cleanly");
    assert!(
        matches!(err, crate::Error::Mux(MuxError::Version(2))),
        "expected Mux(Version(2)), got {err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "version mismatch must fail immediately without waiting for timeout"
    );
}

#[test]
fn mux_v3_rejects_non_multiplexer_and_eof_cleanly() {
    use sheprd_chat_protocol::mux::Error as MuxError;

    // Immediate EOF (e.g. remote `sheprd-acp` missing or exited 2/127).
    let err = super::MuxV3Client::connect_io(
        std::io::Cursor::new(Vec::<u8>::new()),
        std::io::sink(),
        Duration::from_secs(2),
    )
    .err()
    .expect("immediate EOF must fail cleanly");
    assert!(
        matches!(err, crate::Error::Mux(MuxError::NotMultiplexer)),
        "expected Mux(NotMultiplexer) on EOF, got {err:?}"
    );

    // Non-multiplexer stdout (e.g. login banner or legacy binary error).
    let err = super::MuxV3Client::connect_io(
        std::io::Cursor::new(b"Welcome to Ubuntu 24.04 LTS\n".to_vec()),
        std::io::sink(),
        Duration::from_secs(2),
    )
    .err()
    .expect("non-multiplexer stdout must fail cleanly");
    assert!(
        matches!(err, crate::Error::Mux(_)),
        "expected Mux error on banner output, got {err:?}"
    );
}
