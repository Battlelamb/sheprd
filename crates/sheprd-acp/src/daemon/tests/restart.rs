use super::*;

use std::time::Instant;

use sheprd_daemon::{
    protocol::{Agent, BootPolicy, Op, ReplyBody, RunState, ShutdownKind},
    store::Store,
};

#[test]
fn same_boot_daemon_crash_and_restart_reattaches_live_holders_and_chats_with_zero_loss() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));

    // Start daemon #1 on boot "same-boot-42".
    let daemon1 = start_test_daemon(
        paths.clone(),
        "same-boot-42",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let mut client1 = connect_client(&paths, None);
    let term_reply = client1
        .call(Op::SpawnTerminal {
            workspace_id: Some("ws1".to_owned()),
            cwd: "/tmp".to_owned(),
            argv: vec!["zsh".to_owned()],
            env: Vec::new(),
            cols: 90,
            rows: 30,
            boot_policy: BootPolicy::Shell,
            label: Some("main-shell".to_owned()),
        })
        .unwrap();
    let ReplyBody::Terminal(term) = term_reply.result.unwrap() else {
        panic!("expected Terminal");
    };

    let chat_reply = client1
        .call(Op::CreateChat {
            workspace_id: Some("ws1".to_owned()),
            cwd: "/tmp".to_owned(),
            agent: Agent::Codex,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: Some("implement feature".to_owned()),
            title: Some("Active chat".to_owned()),
        })
        .unwrap();
    let ReplyBody::Chat(chat_rec) = chat_reply.result.unwrap() else {
        panic!("expected Chat");
    };
    client1.close();

    assert_eq!(pty.spawn_count(), 1);
    assert_eq!(chat.spawn_count(), 1);
    let holder_state = pty.holder_state(&term.id).unwrap();
    let worker_state = chat.worker_state(&chat_rec.endpoint_id).unwrap();
    assert!(holder_state.alive.load(Ordering::Acquire));
    assert!(worker_state.alive.load(Ordering::Acquire));
    assert_eq!(holder_state.connections_accepted.load(Ordering::SeqCst), 1);
    assert_eq!(worker_state.connections_accepted.load(Ordering::SeqCst), 1);

    // Simulate SIGKILL crash of daemon #1: detached holder & chat worker MUST stay alive!
    // Update the live chat worker's status to Idle while DB still recorded Working so
    // reattachment proves it merges the worker's live Snapshot instead of overwriting it.
    *worker_state.status.lock().unwrap() = Status::Idle;
    daemon1.simulate_crash();
    assert!(holder_state.alive.load(Ordering::Acquire));
    assert!(worker_state.alive.load(Ordering::Acquire));

    // Start daemon #2 on the SAME boot_id.
    let daemon2 = start_test_daemon(
        paths.clone(),
        "same-boot-42",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    // Zero new spawns: both live sockets were reattached directly!
    assert_eq!(pty.spawn_count(), 1);
    assert_eq!(chat.spawn_count(), 1);
    assert_eq!(holder_state.connections_accepted.load(Ordering::SeqCst), 2);
    assert_eq!(worker_state.connections_accepted.load(Ordering::SeqCst), 2);

    let mut client2 = connect_client(&paths, None);
    let state_reply = client2.call(Op::ListState).unwrap();
    let ReplyBody::State(snapshot) = state_reply.result.unwrap() else {
        panic!("expected State");
    };
    assert_eq!(snapshot.terminals.len(), 1);
    assert_eq!(snapshot.terminals[0].id, term.id);
    assert_eq!(snapshot.terminals[0].run_state, RunState::Running);
    assert_eq!(snapshot.chats.len(), 1);
    assert_eq!(snapshot.chats[0].thread_id, chat_rec.thread_id);
    assert_eq!(snapshot.chats[0].run_state, RunState::Idle);

    // Sending input through daemon #2 reaches the EXACT original live holder!
    let send = client2
        .call(Op::SendTerminalInput {
            id: term.id.clone(),
            bytes: b"pwd\n".to_vec(),
        })
        .unwrap();
    assert_eq!(send.result, Ok(ReplyBody::Ok));
    thread::sleep(Duration::from_millis(30));
    assert_eq!(
        *holder_state.inputs.lock().unwrap(),
        vec![b"pwd\n".to_vec()]
    );

    client2.close();
    daemon2.shutdown(ShutdownKind::Graceful);
}

#[test]
fn graceful_shutdown_stamps_store_fast_without_killing_detached_processes() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-graceful-1",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    let mut client = connect_client(&paths, None);
    let ReplyBody::Terminal(term) = client
        .call(Op::SpawnTerminal {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            argv: Vec::new(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
            boot_policy: BootPolicy::Shell,
            label: None,
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Terminal");
    };
    let ReplyBody::Chat(chat_rec) = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: None,
            title: None,
        })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    client.close();

    let holder_state = pty.holder_state(&term.id).unwrap();
    let worker_state = chat.worker_state(&chat_rec.endpoint_id).unwrap();

    let started = Instant::now();
    daemon.shutdown(ShutdownKind::Graceful);
    let elapsed = started.elapsed();
    // Graceful shutdown must be fast (target <50ms; allow generous CI headroom).
    assert!(
        elapsed < Duration::from_secs(1),
        "graceful shutdown took too long: {elapsed:?}"
    );

    // Detached holder and chat worker MUST remain alive!
    assert!(holder_state.alive.load(Ordering::Acquire));
    assert!(worker_state.alive.load(Ordering::Acquire));

    // Store must have ShutdownKind::Graceful + timestamp persisted.
    let store = Store::open(&paths.db_path()).unwrap();
    let (kind, at) = store.last_shutdown().unwrap().unwrap();
    assert_eq!(kind, ShutdownKind::Graceful);
    assert!(at > 0);
}

#[test]
fn same_boot_restart_does_not_relaunch_normally_exited_terminal() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    // Seed a completed `AutoRestart` terminal from the same boot whose holder
    // exited normally (`RunState::Exited`, `closed = false`).
    let store = Store::open(&paths.db_path()).unwrap();
    store
        .upsert_terminal(&sheprd_daemon::protocol::TerminalRecord {
            id: TerminalId::new("term-exited").unwrap(),
            workspace_id: None,
            label: Some("done".to_owned()),
            cwd: "/tmp".to_owned(),
            argv: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "echo done".to_owned(),
            ],
            env: Vec::new(),
            cols: 80,
            rows: 24,
            title: None,
            osc7577: None,
            boot_policy: BootPolicy::AutoRestart,
            run_state: RunState::Exited,
            last_boot_id: Some(BootId::new("boot-same-exited").unwrap()),
            holder_pid: None,
            exit_code: Some(0),
            updated_at: 1,
            closed: false,
        })
        .unwrap();
    drop(store);

    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-same-exited",
        Arc::clone(&pty),
        Arc::clone(&chat),
        fast_revival_config(),
    );

    assert_eq!(
        pty.spawn_count(),
        0,
        "normally exited terminal must not be relaunched on same-boot restart"
    );
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn wake_chat_then_daemon_restart_during_network_wait_preserves_pre_reboot_queue() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};
    use std::sync::atomic::AtomicBool;

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let pre_reboot_chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-pre-reboot".to_owned()),
        title: Some("Pre-reboot task".to_owned()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("cargo test".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: vec!["must survive wake and restart".to_owned()],
        last_boot_id: Some(BootId::new("boot-wr1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-wr1").unwrap())
            .unwrap();
        store.upsert_chat(&pre_reboot_chat).unwrap();
    }

    // Boot #2, Daemon #1: network is not ready yet.
    let net_ready_1 = Arc::new(AtomicBool::new(false));
    let net_gate_1 = Arc::clone(&net_ready_1);
    let revival_1 = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_secs(10),
        network_initial_backoff: Duration::from_millis(10),
        network_max_backoff: Duration::from_millis(20),
        network_probe: Arc::new(move || net_gate_1.load(Ordering::Acquire)),
        threads_dir: None,
    };
    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let daemon1 = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-wr2").unwrap(),
        pty_launcher: pty.clone(),
        chat_launcher: chat_launcher.clone(),
        revival: revival_1,
        in_process: true,
    })
    .unwrap();

    // WakeChat opens the chat while network is down; worker's live queue is empty.
    let mut client1 = connect_client(&paths, None);
    let ReplyBody::Chat(woken) = client1
        .call(Op::WakeChat { thread_id })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert!(woken.queued_prompts.is_empty());
    client1.close();

    // Restart the daemon on the SAME boot BEFORE network ever became ready!
    daemon1.shutdown(ShutdownKind::Graceful);

    // Boot #2, Daemon #2: network is now ready; same-boot reattach must still
    // deliver the durably stashed pre-reboot prompt to the live worker.
    let daemon2 = start_test_daemon(
        paths.clone(),
        "boot-wr2",
        Arc::clone(&pty),
        Arc::clone(&chat_launcher),
        fast_revival_config(),
    );
    thread::sleep(Duration::from_millis(40));

    assert_eq!(chat_launcher.spawn_count(), 1);
    let worker = chat_launcher.worker_state(&endpoint_id).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        2,
        "pre-reboot prompt must survive WakeChat + daemon restart during network wait: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "must survive wake and restart");

    daemon2.shutdown(ShutdownKind::Graceful);

    // Boot #2, Daemon #3: once delivered, a further restart must NOT replay again.
    let daemon3 = start_test_daemon(
        paths,
        "boot-wr2",
        pty,
        Arc::clone(&chat_launcher),
        fast_revival_config(),
    );
    thread::sleep(Duration::from_millis(40));
    assert_eq!(worker.received_prompts.lock().unwrap().len(), 2);
    daemon3.shutdown(ShutdownKind::Graceful);
}

#[test]
fn network_timeout_does_not_overwrite_woken_live_chat() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let pre_reboot_chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-timeout".to_owned()),
        title: Some("Woken before timeout".to_owned()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("cargo check".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: Vec::new(),
        last_boot_id: Some(BootId::new("boot-to1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-to1").unwrap())
            .unwrap();
        store.upsert_chat(&pre_reboot_chat).unwrap();
    }

    let revival_cfg = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_millis(250),
        network_initial_backoff: Duration::from_millis(20),
        network_max_backoff: Duration::from_millis(40),
        network_probe: Arc::new(|| false),
        threads_dir: None,
    };
    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-to2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // WakeChat opens the chat while the network wait is still running.
    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(woken) = client
        .call(Op::WakeChat { thread_id })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    let woken_pid = woken.worker_pid.expect("woken chat must have a live PID");

    // Wait for the network wait to time out and finish revival.
    daemon.wait_for_revival();

    // Timeout must NOT clear the woken worker's PID or overwrite its live state.
    let ReplyBody::State(state) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    let after = state
        .chats
        .iter()
        .find(|c| c.thread_id == thread_id)
        .expect("chat must still exist");
    assert_eq!(after.worker_pid, Some(woken_pid));
    assert_eq!(
        after.last_boot_id.as_ref().map(BootId::as_str),
        Some("boot-to2")
    );

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn unfinished_recovery_delivery_completes_on_restart_despite_claimed_turn() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let turn_id = format!("interrupted-{thread_id}");
    let chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-unfinished".to_owned()),
        title: Some("Interrupted delivery".to_owned()),
        run_state: RunState::Crashed,
        blocked_reason: None,
        last_tool: Some("cargo test".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: Some(turn_id.clone()),
        auto_resume_count: 1,
        queued_prompts: Vec::new(),
        last_boot_id: Some(BootId::new("boot-ud1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        // Simulate a daemon that already claimed this turn in SQLite and marked
        // the recovery prompts claimed, then disconnected before sending them.
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-ud1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
        crate::daemon::recovery_queue::mark_claimed(
            &store,
            thread_id,
            &["finish undelivered task".to_owned()],
        );
    }

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-ud1",
        Arc::clone(&pty),
        Arc::clone(&chat_launcher),
        fast_revival_config(),
    );
    thread::sleep(Duration::from_millis(40));

    // Even though `auto_resume_count == 1` for `turn_id`, the unfinished
    // delivery must complete instead of getting permanently stuck!
    let spawns = chat_launcher.spawns.lock().unwrap().clone();
    assert!(!spawns.is_empty());
    let worker = chat_launcher
        .worker_state(&spawns.last().unwrap().endpoint_id)
        .unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        2,
        "expected RebootContinue + saved task: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "finish undelivered task");

    daemon.shutdown(ShutdownKind::Graceful);

    // Once completed, durable recovery state is cleared so a subsequent restart
    // will NOT replay the task again.
    let store = Store::open(&paths.db_path()).unwrap();
    assert!(!crate::daemon::recovery_queue::has(&store, &thread_id));
}

#[test]
fn wake_chat_live_queue_is_not_replayed_twice_by_reboot_recovery() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};
    use std::sync::atomic::AtomicBool;

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-live-q".to_owned()),
        title: Some("Live queue test".to_owned()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("cargo test".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: vec!["pre-reboot follow-up".to_owned()],
        last_boot_id: Some(BootId::new("boot-lq1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-lq1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
    }

    let net_ready = Arc::new(AtomicBool::new(false));
    let net_gate = Arc::clone(&net_ready);
    let revival_cfg = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_secs(5),
        network_initial_backoff: Duration::from_millis(10),
        network_max_backoff: Duration::from_millis(20),
        network_probe: Arc::new(move || net_gate.load(Ordering::Acquire)),
        threads_dir: None,
    };

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    // Simulate a follow-up already queued on the live worker woken by `WakeChat`.
    *chat_launcher.initial_queued.lock().unwrap() = vec!["live post-reboot follow-up".to_owned()];

    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-lq2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(woken) = client
        .call(Op::WakeChat { thread_id })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(woken.queued_prompts, vec!["live post-reboot follow-up"]);

    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();

    assert_eq!(chat_launcher.spawn_count(), 1);
    thread::sleep(Duration::from_millis(40));
    let worker = chat_launcher.worker_state(&endpoint_id).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        2,
        "reboot recovery must replay only pre-reboot prompts, not live worker queue: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "pre-reboot follow-up");

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn replacement_worker_after_partial_delivery_still_receives_handoff_and_remaining_tasks() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let threads_dir = temp.path().join("threads");
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let old_endpoint = EndpointId::random();
    let turn_id = format!("interrupted-{thread_id}");
    // Save prior transcript so handoff fallback quotes it into `final_prompt`.
    {
        let mut writer =
            sheprd_chat_protocol::thread::file::Writer::open(&threads_dir, &thread_id).unwrap();
        let entry = sample_user_entry(1, "Original task context before replacement");
        writer.append(&[&entry]).unwrap();
    }

    let chat = ChatRecord {
        thread_id,
        endpoint_id: old_endpoint.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-dead".to_owned()),
        title: Some("Partial delivery".to_owned()),
        run_state: RunState::Crashed,
        blocked_reason: None,
        last_tool: Some("cargo test".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: Some(turn_id),
        auto_resume_count: 1,
        queued_prompts: Vec::new(),
        last_boot_id: Some(BootId::new("boot-rep1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        // Simulate an earlier worker that acknowledged RebootContinue on
        // `old_endpoint` (PID 99991) and then crashed before receiving the
        // remaining queued user task.
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-rep1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
        let saved = serde_json::json!({
            thread_id.to_string(): {
                "prompts": ["remaining follow-up task"],
                "continuation_claimed": true,
                "continuation_worker": {
                    "endpoint_id": old_endpoint,
                    "pid": 99991
                }
            }
        });
        store
            .set_meta("pending_recovery_prompts", &saved.to_string())
            .unwrap();
    }

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    // Force native resume to fail so recovery launches a fresh replacement
    // worker that depends on `final_prompt` for saved conversation history.
    chat_launcher
        .fail_native_resume_once
        .store(true, Ordering::Release);
    let mut cfg = fast_revival_config();
    cfg.threads_dir = Some(threads_dir);

    let daemon = start_test_daemon(
        paths.clone(),
        "boot-rep1",
        pty,
        Arc::clone(&chat_launcher),
        cfg,
    );
    thread::sleep(Duration::from_millis(40));

    let spawns = chat_launcher.spawns.lock().unwrap().clone();
    let replacement = spawns
        .iter()
        .find(|s| s.resume_session_id.is_none())
        .expect("expected fresh fallback replacement worker");
    let worker = chat_launcher
        .worker_state(&replacement.endpoint_id)
        .unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        2,
        "replacement worker must receive handoff final_prompt + remaining task: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert!(prompts[0].contains("Original task context before replacement"));
    assert_eq!(prompts[1], "remaining follow-up task");

    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn queue_full_rejection_preserves_live_worker_and_retries_when_space_opens() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};
    use std::sync::atomic::AtomicBool;

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-qfull".to_owned()),
        title: Some("Busy chat".to_owned()),
        run_state: RunState::Working,
        blocked_reason: None,
        last_tool: Some("cargo test".to_owned()),
        auto_continue: true,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: vec!["task 1".to_owned(), "task 2".to_owned()],
        last_boot_id: Some(BootId::new("boot-qf1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-qf1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
    }

    let net_ready = Arc::new(AtomicBool::new(false));
    let net_gate = Arc::clone(&net_ready);
    let revival_cfg = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_secs(5),
        network_initial_backoff: Duration::from_millis(10),
        network_max_backoff: Duration::from_millis(20),
        network_probe: Arc::new(move || net_gate.load(Ordering::Acquire)),
        threads_dir: None,
    };

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    // Accept RebootContinue + "task 1" (2 prompts), reject "task 2" with QueueFull
    // and then emit Status::Idle so space opens and deferred flush delivers "task 2".
    *chat_launcher.queue_full_once_after_prompts.lock().unwrap() = Some(2);

    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-qf2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(_) = client
        .call(Op::WakeChat { thread_id })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };

    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();

    // Wait briefly for the deferred flush triggered by Status::Idle to deliver "task 2".
    let worker = chat_launcher.worker_state(&endpoint_id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if worker.received_prompts.lock().unwrap().len() >= 3 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        chat_launcher.stop_call_count(),
        0,
        "QueueFull must NEVER stop the healthy live worker"
    );
    assert_eq!(chat_launcher.spawn_count(), 1);
    assert!(worker.alive.load(Ordering::Acquire));

    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        3,
        "expected RebootContinue + task 1 + task 2: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "task 1");
    assert_eq!(prompts[2], "task 2");

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn saved_recovery_tasks_survive_subsequent_reboot_even_when_chat_is_idle() {
    use sheprd_daemon::protocol::{ChatRecord, EndpointId, ThreadId};

    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let thread_id = ThreadId::random();
    let endpoint_id = EndpointId::random();
    let turn_id = format!("interrupted-{thread_id}");
    let chat = ChatRecord {
        thread_id,
        endpoint_id: endpoint_id.clone(),
        workspace_id: None,
        cwd: "/tmp".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some("sess-re-reboot".to_owned()),
        title: Some("Idle with saved tasks".to_owned()),
        run_state: RunState::Idle,
        blocked_reason: None,
        last_tool: None,
        auto_continue: true,
        auto_resume_turn_id: Some(turn_id),
        auto_resume_count: 1,
        queued_prompts: Vec::new(),
        last_boot_id: Some(BootId::new("boot-rb1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-rb1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
        crate::daemon::recovery_queue::mark_claimed(
            &store,
            thread_id,
            &["survives next reboot".to_owned()],
        );
    }

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-rb2",
        pty,
        Arc::clone(&chat_launcher),
        fast_revival_config(),
    );
    thread::sleep(Duration::from_millis(40));

    let spawns = chat_launcher.spawns.lock().unwrap().clone();
    assert_eq!(spawns.len(), 1);
    let worker = chat_launcher.worker_state(&spawns[0].endpoint_id).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        2,
        "expected RebootContinue + saved task: {prompts:?}"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "survives next reboot");

    daemon.shutdown(ShutdownKind::Graceful);
}
