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
