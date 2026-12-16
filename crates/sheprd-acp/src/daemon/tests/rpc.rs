use super::*;

use sheprd_daemon::{
    protocol::{
        Agent, BootPolicy, CommandId, Edit, EventKind, Op, ReplyBody, RpcErrorCode, RunState,
        ShutdownKind,
    },
    scrollback::RingLog,
};

#[test]
fn stream0_rpc_roundtrip_idempotency_and_gapless_events() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-rpc-1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let (welcome, mut client) =
        DaemonClient::connect(&paths.daemon_socket_path().unwrap(), None).unwrap();
    assert_eq!(welcome.boot_id.as_str(), "boot-rpc-1");
    assert_eq!(welcome.seq, 0);

    // Ping & Info
    let pong = client.call(Op::Ping).unwrap();
    assert_eq!(pong.result, Ok(ReplyBody::Pong));

    let info = client.call(Op::Info).unwrap();
    let ReplyBody::Info(snapshot) = info.result.unwrap() else {
        panic!("expected Info");
    };
    assert_eq!(snapshot.boot_id.as_str(), "boot-rpc-1");
    assert_eq!(snapshot.terminal_count, 0);
    assert_eq!(snapshot.chat_count, 0);

    // EditSpaces with idempotency receipt replay
    let space_cmd = CommandId::random();
    let keep_ws: Edit = serde_json::from_value(serde_json::json!({
        "keep_workspace": {
            "id": "work",
            "label": "Work",
            "custom": true,
            "cwd": "/tmp"
        }
    }))
    .unwrap();
    let edit_op = Op::EditSpaces {
        edits: vec![keep_ws.clone()],
    };
    let reply1 = client.call_with_id(space_cmd, edit_op.clone()).unwrap();
    let ReplyBody::Spaces { version: v1, .. } = reply1.result.clone().unwrap() else {
        panic!("expected Spaces");
    };
    assert_eq!(v1, 1);

    // Replaying the exact same CommandId returns the cached receipt with identical seq and version.
    let reply2 = client.call_with_id(space_cmd, edit_op).unwrap();
    assert_eq!(reply1, reply2);

    // Sending the duplicate workspace under a *new* CommandId is rejected with SpacesRejected.
    let dup_reply = client
        .call(Op::EditSpaces {
            edits: vec![keep_ws],
        })
        .unwrap();
    assert_eq!(
        dup_reply.result.unwrap_err().code,
        RpcErrorCode::SpacesRejected
    );

    // SpawnTerminal with strict idempotency
    let spawn_cmd = CommandId::random();
    let spawn_op = Op::SpawnTerminal {
        workspace_id: Some("work".to_owned()),
        cwd: "/tmp".to_owned(),
        argv: vec!["bash".to_owned()],
        env: vec![("FOO".to_owned(), "bar".to_owned())],
        cols: 120,
        rows: 40,
        boot_policy: BootPolicy::AutoRestart,
        label: Some("dev".to_owned()),
    };
    let spawn_r1 = client.call_with_id(spawn_cmd, spawn_op.clone()).unwrap();
    let spawn_r2 = client.call_with_id(spawn_cmd, spawn_op).unwrap();
    assert_eq!(spawn_r1, spawn_r2);
    assert_eq!(pty.spawn_count(), 1);
    let ReplyBody::Terminal(term) = spawn_r1.result.unwrap() else {
        panic!("expected Terminal");
    };
    assert_eq!(term.cols, 120);
    assert_eq!(term.rows, 40);
    assert_eq!(term.run_state, RunState::Running);

    // Resize, UpdateTerminalMeta, SendTerminalInput, CaptureTerminal
    let resize = client
        .call(Op::ResizeTerminal {
            id: term.id.clone(),
            cols: 100,
            rows: 30,
        })
        .unwrap();
    let ReplyBody::Terminal(resized) = resize.result.unwrap() else {
        panic!("expected Terminal");
    };
    assert_eq!((resized.cols, resized.rows), (100, 30));

    let meta = client
        .call(Op::UpdateTerminalMeta {
            id: term.id.clone(),
            boot_policy: Some(BootPolicy::Confirm),
            label: Some(Some("renamed".to_owned())),
        })
        .unwrap();
    let ReplyBody::Terminal(updated) = meta.result.unwrap() else {
        panic!("expected Terminal");
    };
    assert_eq!(updated.boot_policy, BootPolicy::Confirm);
    assert_eq!(updated.label.as_deref(), Some("renamed"));

    let input_reply = client
        .call(Op::SendTerminalInput {
            id: term.id.clone(),
            bytes: b"echo hi\n".to_vec(),
        })
        .unwrap();
    assert_eq!(input_reply.result, Ok(ReplyBody::Ok));
    thread::sleep(Duration::from_millis(30));
    let holder_state = pty.holder_state(&term.id).unwrap();
    assert_eq!(
        *holder_state.inputs.lock().unwrap(),
        vec![b"echo hi\n".to_vec()]
    );
    assert_eq!(*holder_state.resizes.lock().unwrap(), vec![(100, 30)]);

    let capture = client
        .call(Op::CaptureTerminal {
            id: term.id.clone(),
            max_bytes: Some(1024),
        })
        .unwrap();
    let ReplyBody::Capture { bytes } = capture.result.unwrap() else {
        panic!("expected Capture");
    };
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        format!("scrollback-for-{}", term.id.as_str())
    );

    // CreateChat, SetChatAutoContinue, WakeChat, ArchiveChat, DeleteChat
    let chat_cmd = CommandId::random();
    let create_chat = Op::CreateChat {
        workspace_id: Some("work".to_owned()),
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        model: Some("sonnet".to_owned()),
        mode: None,
        auto_accept: true,
        prompt: Some("hello agent".to_owned()),
        title: Some("First chat".to_owned()),
    };
    let chat_r1 = client.call_with_id(chat_cmd, create_chat.clone()).unwrap();
    let chat_r2 = client.call_with_id(chat_cmd, create_chat).unwrap();
    assert_eq!(chat_r1, chat_r2);
    assert_eq!(chat.spawn_count(), 1);
    let ReplyBody::Chat(created_chat) = chat_r1.result.unwrap() else {
        panic!("expected Chat");
    };
    assert!(created_chat.auto_continue);
    assert_eq!(created_chat.run_state, RunState::Working);
    // Initial worker Snapshot must already be merged into the registered record.
    assert_eq!(
        created_chat.session_id.as_deref(),
        Some(format!("sess-{}", created_chat.thread_id).as_str())
    );

    let toggled = client
        .call(Op::SetChatAutoContinue {
            thread_id: created_chat.thread_id,
            enabled: false,
        })
        .unwrap();
    let ReplyBody::Chat(toggled_chat) = toggled.result.unwrap() else {
        panic!("expected Chat");
    };
    assert!(!toggled_chat.auto_continue);

    // ListState snapshot & event sequence continuity
    let state_reply = client.call(Op::ListState).unwrap();
    let ReplyBody::State(state) = state_reply.result.unwrap() else {
        panic!("expected State");
    };
    assert_eq!(state.spaces_version, 1);
    assert_eq!(state.terminals.len(), 1);
    assert_eq!(state.chats.len(), 1);
    let snapshot_seq = state.seq;

    // Drain events received on client 1 and verify monotonic sequence with no gaps.
    let mut seqs = Vec::new();
    while let Some(ev) = client.next_event(Duration::from_millis(50)).unwrap() {
        seqs.push(ev.seq);
    }
    assert_eq!(seqs.first().copied(), Some(1));
    assert_eq!(seqs.last().copied(), Some(snapshot_seq));
    for pair in seqs.windows(2) {
        assert_eq!(pair[1], pair[0] + 1, "event sequence must be gapless");
    }

    // Second subscriber joining with `after_seq = Some(2)` catches up cleanly without gaps.
    let (w2, mut client2) =
        DaemonClient::connect(&paths.daemon_socket_path().unwrap(), Some(2)).unwrap();
    assert_eq!(w2.seq, snapshot_seq);
    let mut caught_up = Vec::new();
    while let Some(ev) = client2.next_event(Duration::from_millis(50)).unwrap() {
        caught_up.push(ev.seq);
    }
    let expected: Vec<u64> = (3..=snapshot_seq).collect();
    assert_eq!(caught_up, expected);

    // KillTerminal removes terminal and emits TerminalRemoved.
    let kill = client
        .call(Op::KillTerminal {
            id: term.id.clone(),
        })
        .unwrap();
    assert_eq!(kill.result, Ok(ReplyBody::Ok));
    let removed_ev = client2
        .next_event(Duration::from_millis(200))
        .unwrap()
        .unwrap();
    assert_eq!(removed_ev.seq, snapshot_seq + 1);
    assert_eq!(
        removed_ev.kind,
        EventKind::TerminalRemoved {
            id: term.id.clone()
        }
    );

    // ArchiveChat & DeleteChat
    let archived = client
        .call(Op::ArchiveChat {
            thread_id: created_chat.thread_id,
        })
        .unwrap();
    assert_eq!(archived.result, Ok(ReplyBody::Ok));
    let deleted = client
        .call(Op::DeleteChat {
            thread_id: created_chat.thread_id,
        })
        .unwrap();
    assert_eq!(deleted.result, Ok(ReplyBody::Ok));

    // NotFound error for unknown terminal
    let missing = client
        .call(Op::KillTerminal {
            id: TerminalId::new("missing-term").unwrap(),
        })
        .unwrap();
    assert_eq!(missing.result.unwrap_err().code, RpcErrorCode::NotFound);

    client.close();
    client2.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn single_instance_lock_rejects_second_daemon_and_capture_falls_back_to_ring_log() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-lock-1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    // Second daemon on the same state dir must fail with AlreadyRunning.
    let second = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-lock-1").unwrap(),
        pty_launcher: pty.clone(),
        chat_launcher: chat.clone(),
        revival: fast_revival_config(),
        in_process: true,
    });
    assert!(matches!(second, Err(Error::AlreadyRunning { .. })));

    // Verify CaptureTerminal falls back to disk RingLog when holder is not attached.
    let mut client = connect_client(&paths, None);
    let term_id = TerminalId::new("disk-only-term").unwrap();
    {
        let dir = paths.scrollback_dir(&term_id).unwrap();
        let mut ring = RingLog::open(&dir).unwrap();
        ring.append(b"hello from disk ring\r\n").unwrap();
        let state = daemon.shared.lock_state();
        state
            .store
            .upsert_terminal(&sheprd_daemon::protocol::TerminalRecord {
                id: term_id.clone(),
                workspace_id: None,
                label: None,
                cwd: "/tmp".to_owned(),
                argv: Vec::new(),
                env: Vec::new(),
                cols: 80,
                rows: 24,
                title: None,
                osc7577: None,
                boot_policy: BootPolicy::Shell,
                run_state: RunState::Exited,
                last_boot_id: Some(BootId::new("boot-lock-1").unwrap()),
                holder_pid: None,
                exit_code: Some(0),
                updated_at: 1,
                closed: false,
            })
            .unwrap();
    }
    let cap = client
        .call(Op::CaptureTerminal {
            id: term_id,
            max_bytes: Some(4096),
        })
        .unwrap();
    let ReplyBody::Capture { bytes } = cap.result.unwrap() else {
        panic!("expected Capture");
    };
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("hello from disk ring"));

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn concurrent_retries_of_same_command_id_deduplicate_in_flight() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::with_spawn_delay(Duration::from_millis(120));
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-dedup-1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let cmd_id = CommandId::random();
    let op = Op::SpawnTerminal {
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        argv: vec!["bash".to_owned()],
        env: Vec::new(),
        cols: 80,
        rows: 24,
        boot_policy: BootPolicy::Shell,
        label: Some("once".to_owned()),
    };

    let barrier = Arc::new(std::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let p = paths.clone();
        let op = op.clone();
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let mut client = connect_client(&p, None);
            b.wait();
            let reply = client.call_with_id(cmd_id, op).unwrap();
            client.close();
            reply
        }));
    }

    let r1 = handles.remove(0).join().unwrap();
    let r2 = handles.remove(0).join().unwrap();
    assert_eq!(r1, r2);
    assert_eq!(
        pty.spawn_count(),
        1,
        "concurrent retry must never spawn a duplicate terminal"
    );

    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn wake_chat_probes_live_archived_worker_instead_of_spawning_duplicate() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-wake-1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(created) = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: None,
            title: Some("Archived chat".to_owned()),
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(chat.spawn_count(), 1);
    let worker = chat.worker_state(&created.endpoint_id).unwrap();
    assert_eq!(worker.connections_accepted.load(Ordering::SeqCst), 1);

    // Archive detaches daemon observer while leaving the worker running.
    assert_eq!(
        client
            .call(Op::ArchiveChat {
                thread_id: created.thread_id
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );
    assert!(worker.alive.load(Ordering::Acquire));

    // WakeChat MUST probe and attach to the existing live worker without spawning a duplicate.
    let ReplyBody::Chat(woken) = client
        .call(Op::WakeChat {
            thread_id: created.thread_id,
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(chat.spawn_count(), 1);
    assert_eq!(woken.worker_pid, created.worker_pid);
    assert!(!woken.archived);
    assert_eq!(worker.connections_accepted.load(Ordering::SeqCst), 2);

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn expired_after_seq_cursor_is_rejected_after_restart_and_history_eviction() {
    use crate::daemon::events::{CursorExpired, EventBus, MAX_EVENT_HISTORY};
    use sheprd_daemon::protocol::{
        ClientFrame, ClientKind, Hello, ServerFrame, read_frame, write_frame,
    };
    use std::io::{BufReader, BufWriter};

    // Unit-level check for EventBus history eviction and future cursors.
    let mut bus = EventBus::new(0);
    for idx in 0..(MAX_EVENT_HISTORY + 5) {
        bus.publish(EventKind::RevivalProgress {
            total: 10,
            completed: idx as u32,
            failed: 0,
        });
    }
    assert_eq!(bus.subscribe(Some(0)).err(), Some(CursorExpired));
    assert_eq!(bus.subscribe(Some(4)).err(), Some(CursorExpired));
    assert!(bus.subscribe(Some(5)).is_ok());
    assert!(bus.subscribe(Some(bus.current_seq())).is_ok());
    assert_eq!(
        bus.subscribe(Some(bus.current_seq() + 1)).err(),
        Some(CursorExpired)
    );

    // End-to-end check across a daemon restart: persisted seq > 0 with empty
    // in-memory history rejects older after_seq before Welcome.
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));

    let daemon1 = start_test_daemon(
        paths.clone(),
        "boot-seq1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );
    let mut c1 = connect_client(&paths, None);
    let keep_ws: Edit = serde_json::from_value(serde_json::json!({
        "keep_workspace": {
            "id": "ws-seq",
            "label": "Seq",
            "custom": true,
            "cwd": "/tmp"
        }
    }))
    .unwrap();
    let _ = c1
        .call(Op::EditSpaces {
            edits: vec![keep_ws],
        })
        .unwrap();
    let ReplyBody::State(snap) = c1.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    assert!(snap.seq >= 1);
    c1.close();
    daemon1.shutdown(ShutdownKind::Graceful);

    let daemon2 = start_test_daemon(paths.clone(), "boot-seq1", pty, chat, fast_revival_config());

    // Stale cursor (0 < snap.seq) MUST be rejected cleanly before Welcome.
    let conn =
        Connection::connect(&paths.daemon_socket_path().unwrap(), Duration::from_secs(2)).unwrap();
    let (reader, writer, _closer) = conn.split().unwrap();
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);
    write_frame(
        &mut writer,
        &ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: sheprd_daemon::protocol::VERSION,
            revision: sheprd_daemon::protocol::REVISION,
            after_seq: Some(0),
        }),
    )
    .unwrap();
    let welcome: Option<ServerFrame> = read_frame(&mut reader).ok().flatten();
    assert!(
        welcome.is_none(),
        "expired after_seq cursor should close before Welcome"
    );

    // Fresh reconnect (`after_seq: None`) and up-to-date cursor (`Some(snap.seq)`) succeed.
    let (w2, c2) = DaemonClient::connect(&paths.daemon_socket_path().unwrap(), None).unwrap();
    assert_eq!(w2.seq, snap.seq);
    c2.close();
    let (w3, c3) =
        DaemonClient::connect(&paths.daemon_socket_path().unwrap(), Some(snap.seq)).unwrap();
    assert_eq!(w3.seq, snap.seq);
    c3.close();

    daemon2.shutdown(ShutdownKind::Graceful);
}

#[test]
fn stale_chat_disconnect_after_archive_and_wake_does_not_remove_new_connection() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-stale-disc",
        pty,
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(created) = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: None,
            title: Some("Cycle".to_owned()),
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };

    // Rapid ArchiveChat -> WakeChat cycles so the old observer's Disconnected
    // event races with registering the replacement handle.
    for _ in 0..5 {
        assert_eq!(
            client
                .call(Op::ArchiveChat {
                    thread_id: created.thread_id,
                })
                .unwrap()
                .result,
            Ok(ReplyBody::Ok)
        );
        let wake = client
            .call(Op::WakeChat {
                thread_id: created.thread_id,
            })
            .unwrap()
            .result
            .unwrap();
        assert!(matches!(wake, ReplyBody::Chat(_)));
    }

    // Wait for every old observer Disconnected event to drain through supervisor.
    thread::sleep(Duration::from_millis(80));

    // A subsequent WakeChat MUST still see the active handle (already_live) and
    // NOT open yet another connection or spawn a second worker!
    let worker = chat.worker_state(&created.endpoint_id).unwrap();
    let conns_before = worker.connections_accepted.load(Ordering::SeqCst);
    let wake = client
        .call(Op::WakeChat {
            thread_id: created.thread_id,
        })
        .unwrap()
        .result
        .unwrap();
    assert!(matches!(wake, ReplyBody::Chat(_)));
    assert_eq!(
        worker.connections_accepted.load(Ordering::SeqCst),
        conns_before
    );
    assert_eq!(chat.spawn_count(), 1);

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn crash_retry_of_create_chat_before_receipt_reuses_durable_claim_without_duplicate() {
    use sheprd_daemon::{
        protocol::{ChatRecord, EndpointId, ThreadId},
        store::Store,
    };

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let cmd_id = CommandId::random();
    let orig_thread = ThreadId::random();
    let orig_endpoint = EndpointId::random();

    // Seed the exact mid-crash SQLite state: durable pre-launch claim and chat
    // record persisted (and live detached worker already running on same boot),
    // BEFORE `command_receipts` was committed!
    let spawned = chat
        .spawn(&SpawnChatSpec {
            thread_id: orig_thread,
            endpoint_id: orig_endpoint.clone(),
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            resume_session_id: None,
            title: Some("Durable".to_owned()),
        })
        .unwrap();
    let spawned_pid = spawned.pid;
    drop(spawned);
    assert_eq!(chat.spawn_count(), 1);

    {
        let store = Store::open(&paths.db_path()).unwrap();
        let boot = BootId::new("boot-crash-retry").unwrap();
        store.set_boot_id(&boot).unwrap();
        store
            .upsert_chat(&ChatRecord {
                thread_id: orig_thread,
                endpoint_id: orig_endpoint.clone(),
                workspace_id: None,
                cwd: "/tmp".to_owned(),
                agent: Agent::Claude,
                adapter: 0,
                session_id: Some("sess-orig".to_owned()),
                title: Some("Durable".to_owned()),
                run_state: RunState::Working,
                blocked_reason: None,
                last_tool: None,
                auto_continue: true,
                auto_resume_turn_id: None,
                auto_resume_count: 0,
                queued_prompts: Vec::new(),
                last_boot_id: Some(boot),
                worker_pid: spawned_pid,
                archived: false,
                updated_at: 1,
            })
            .unwrap();
        let pending_json = serde_json::json!({
            cmd_id.0.to_string(): {
                "kind": "chat",
                "thread_id": orig_thread,
                "endpoint_id": orig_endpoint,
            }
        })
        .to_string();
        store.set_meta("pending_creates", &pending_json).unwrap();
    }

    let daemon = start_test_daemon(
        paths.clone(),
        "boot-crash-retry",
        pty,
        Arc::clone(&chat),
        fast_revival_config(),
    );
    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(retried) = client
        .call_with_id(
            cmd_id,
            Op::CreateChat {
                workspace_id: None,
                cwd: "/tmp".to_owned(),
                agent: Agent::Claude,
                model: None,
                mode: None,
                auto_accept: false,
                prompt: Some("initial prompt".to_owned()),
                title: Some("Durable".to_owned()),
            },
        )
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(retried.thread_id, orig_thread);
    assert_eq!(retried.endpoint_id, orig_endpoint);
    assert_eq!(
        chat.spawn_count(),
        1,
        "crash retry must reuse the durable pre-launch claim instead of spawning a duplicate chat"
    );

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn live_holder_disconnect_reattaches_and_remains_killable() {
    use std::time::Instant;

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-holder-reattach",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );
    let mut client = connect_client(&paths, None);

    let ReplyBody::Terminal(term) = client
        .call(Op::SpawnTerminal {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            argv: vec!["/bin/sh".to_owned()],
            env: Vec::new(),
            cols: 80,
            rows: 24,
            boot_policy: BootPolicy::Shell,
            label: Some("overflow-test".to_owned()),
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Terminal");
    };

    let holder = pty.holder_state(&term.id).unwrap();
    assert_eq!(holder.connections_accepted.load(Ordering::SeqCst), 1);
    assert!(holder.alive.load(Ordering::Acquire));

    // Simulate `pty-holder` disconnecting the daemon client socket on input
    // queue overflow while leaving the holder and shell running.
    holder
        .disconnect_on_next_input
        .store(true, Ordering::SeqCst);
    assert_eq!(
        client
            .call(Op::SendTerminalInput {
                id: term.id.clone(),
                bytes: b"overflow-trigger\n".to_vec(),
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );

    // Supervisor must probe the live socket and reattach instead of marking Crashed.
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && holder.connections_accepted.load(Ordering::SeqCst) < 2 {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        holder.connections_accepted.load(Ordering::SeqCst) >= 2,
        "daemon should reattach to still-running holder after client disconnect"
    );

    let ReplyBody::State(snapshot) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    let listed = snapshot
        .terminals
        .iter()
        .find(|t| t.id == term.id)
        .expect("terminal should still be listed");
    assert_eq!(listed.run_state, RunState::Running);

    // A subsequent KillTerminal must reach and terminate the live holder.
    assert_eq!(
        client
            .call(Op::KillTerminal {
                id: term.id.clone(),
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );
    let kill_deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < kill_deadline && holder.alive.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !holder.alive.load(Ordering::Acquire),
        "KillTerminal must shut down the live holder"
    );

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn crash_retry_after_spawn_before_settings_and_prompt_delivers_task_and_keeps_pid() {
    use sheprd_chat_protocol::Command as ChatCommand;
    use sheprd_daemon::{
        protocol::{EndpointId, ThreadId},
        store::Store,
    };

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let cmd_id = CommandId::random();
    let orig_thread = ThreadId::random();
    let orig_endpoint = EndpointId::random();

    // Simulate a crash right AFTER worker spawn, BEFORE initial settings,
    // initial prompt, or the SQLite `chats` row were written!
    let spawned = chat
        .spawn(&SpawnChatSpec {
            thread_id: orig_thread,
            endpoint_id: orig_endpoint.clone(),
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            resume_session_id: None,
            title: Some("Mid-launch".to_owned()),
        })
        .unwrap();
    let expected_pid = spawned.pid.unwrap();
    drop(spawned);
    assert_eq!(chat.spawn_count(), 1);

    {
        let store = Store::open(&paths.db_path()).unwrap();
        let boot = BootId::new("boot-mid-launch").unwrap();
        store.set_boot_id(&boot).unwrap();
        let pending_json = serde_json::json!({
            cmd_id.0.to_string(): {
                "kind": "chat",
                "thread_id": orig_thread,
                "endpoint_id": orig_endpoint,
                "worker_pid": expected_pid,
                "boot_id": "boot-mid-launch",
                "auto_accept_acked": true,
                "mode_acked": false,
                "model_acked": false,
                "prompt_acked": false,
            }
        })
        .to_string();
        store.set_meta("pending_creates", &pending_json).unwrap();
    }

    let daemon = start_test_daemon(
        paths.clone(),
        "boot-mid-launch",
        pty,
        Arc::clone(&chat),
        fast_revival_config(),
    );
    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(retried) = client
        .call_with_id(
            cmd_id,
            Op::CreateChat {
                workspace_id: None,
                cwd: "/tmp".to_owned(),
                agent: Agent::Claude,
                model: Some("sonnet".to_owned()),
                mode: Some("plan".to_owned()),
                auto_accept: true,
                prompt: Some("finish the migration".to_owned()),
                title: Some("Mid-launch".to_owned()),
            },
        )
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(retried.thread_id, orig_thread);
    assert_eq!(retried.endpoint_id, orig_endpoint);
    assert_eq!(retried.worker_pid, Some(expected_pid));
    assert_eq!(chat.spawn_count(), 1);

    // Worker must skip the already-acked SetAutoAccept while delivering the
    // remaining unacked settings (SetMode, SetOption) AND the initial prompt!
    let worker = chat.worker_state(&orig_endpoint).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts, vec!["finish the migration"]);
    let commands = worker.received_commands.lock().unwrap().clone();
    assert!(!commands.contains(&ChatCommand::SetAutoAccept { on: true }));
    assert!(commands.contains(&ChatCommand::SetMode {
        id: "plan".to_owned()
    }));

    // Deleting the recovered chat must pass the real live PID (not None) to stop_worker!
    assert_eq!(
        client
            .call(Op::DeleteChat {
                thread_id: orig_thread,
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );
    let stops = chat.stop_calls.lock().unwrap().clone();
    assert_eq!(stops, vec![Some(expected_pid)]);
    assert!(!worker.alive.load(Ordering::Acquire));

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}
