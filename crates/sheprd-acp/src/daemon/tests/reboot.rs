use super::*;

use std::sync::atomic::AtomicUsize;

use sheprd_daemon::{
    protocol::{
        Agent, BootPolicy, ChatRecord, EventKind, Op, ReplyBody, ResumeCommand, RunState,
        ShutdownKind, TerminalRecord, ThreadId,
    },
    store::Store,
};

use super::super::revival::{INTERRUPTED_APPROVAL_NOTICE, MAX_CONCURRENT_BOOT_SPAWNS};

fn make_terminal(id: &str, boot: &str, policy: BootPolicy, argv: Vec<&str>) -> TerminalRecord {
    TerminalRecord {
        id: TerminalId::new(id).unwrap(),
        workspace_id: Some("ws1".to_owned()),
        label: Some(id.to_owned()),
        labels: Default::default(),
        cwd: "/workspace/app".to_owned(),
        argv: argv.into_iter().map(str::to_owned).collect(),
        env: Vec::new(),
        cols: 120,
        rows: 40,
        title: None,
        foreground: None,
        reporter: None,
        osc7577: None,
        boot_policy: policy,
        run_state: RunState::Running,
        last_boot_id: Some(BootId::new(boot).unwrap()),
        holder_pid: Some(1234),
        exit_code: None,
        updated_at: 100,
        closed: false,
    }
}

fn make_chat(
    boot: &str,
    run_state: RunState,
    auto_continue: bool,
    blocked_reason: Option<&str>,
    last_tool: Option<&str>,
    queued_prompts: Vec<&str>,
) -> ChatRecord {
    let thread_id = ThreadId::random();
    ChatRecord {
        thread_id,
        endpoint_id: EndpointId::random(),
        workspace_id: Some("ws1".to_owned()),
        cwd: "/workspace/app".to_owned(),
        agent: Agent::Claude,
        adapter: 0,
        session_id: Some(format!("native-{thread_id}")),
        title: Some("Pre-reboot task".to_owned()),
        run_state,
        blocked_reason: blocked_reason.map(str::to_owned),
        last_tool: last_tool.map(str::to_owned),
        auto_continue,
        auto_resume_turn_id: Some(format!("turn-before-reboot-{thread_id}")),
        auto_resume_count: 0,
        queued_prompts: queued_prompts.into_iter().map(str::to_owned).collect(),
        last_boot_id: Some(BootId::new(boot).unwrap()),
        worker_pid: Some(9999),
        archived: false,
        updated_at: 100,
    }
}

#[test]
fn simulated_os_reboot_revives_terminals_with_cap_and_enforces_chat_auto_continue_safety_rails() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    // Seed pre-reboot database state under "boot-old" with Graceful shutdown.
    let working_chat = make_chat(
        "boot-old",
        RunState::Working,
        true,
        None,
        Some("cargo test"),
        vec!["check docs too", "summarize diff"],
    );
    let blocked_chat = make_chat(
        "boot-old",
        RunState::Blocked,
        true,
        Some("Approve git push"),
        Some("bash"),
        vec!["do not run me automatically"],
    );
    let opt_out_chat = make_chat(
        "boot-old",
        RunState::Working,
        false,
        None,
        Some("grep"),
        Vec::new(),
    );

    {
        let mut store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-old").unwrap())
            .unwrap();
        store.record_graceful_shutdown(1_700_000_000_000).unwrap();

        // 8 terminals to exercise the 6-concurrent spawn throttle and all BootPolicy modes.
        let mut t_osc = make_terminal("term-osc", "boot-old", BootPolicy::Shell, vec!["zsh"]);
        t_osc.osc7577 = Some(ResumeCommand {
            argv: vec!["nvim".to_owned(), "src/main.rs".to_owned()],
            cwd: Some("/workspace/app/sub".to_owned()),
            pid: 777,
            time: 1_700_000_000,
        });
        store.upsert_terminal(&t_osc).unwrap();
        store
            .upsert_terminal(&make_terminal(
                "term-auto",
                "boot-old",
                BootPolicy::AutoRestart,
                vec!["npm".to_owned().as_str(), "run", "dev"],
            ))
            .unwrap();
        store
            .upsert_terminal(&make_terminal(
                "term-confirm",
                "boot-old",
                BootPolicy::Confirm,
                vec!["cargo", "watch"],
            ))
            .unwrap();
        for idx in 0..5 {
            store
                .upsert_terminal(&make_terminal(
                    &format!("term-shell-{idx}"),
                    "boot-old",
                    BootPolicy::Shell,
                    vec!["bash"],
                ))
                .unwrap();
        }

        store.upsert_chat(&working_chat).unwrap();
        store.upsert_chat(&blocked_chat).unwrap();
        store.upsert_chat(&opt_out_chat).unwrap();
    }

    // Injectable network probe that fails twice before becoming ready.
    let probe_calls = Arc::new(AtomicUsize::new(0));
    let probe_counter = Arc::clone(&probe_calls);
    let revival_cfg = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: MAX_CONCURRENT_BOOT_SPAWNS,
        network_max_wait: Duration::from_secs(2),
        network_initial_backoff: Duration::from_millis(5),
        network_max_backoff: Duration::from_millis(20),
        network_probe: Arc::new(move || probe_counter.fetch_add(1, Ordering::SeqCst) >= 2),
        threads_dir: None,
    };

    let pty = FakePtyLauncher::with_spawn_delay(Duration::from_millis(25));
    let chat = FakeChatLauncher::new(temp.path().join("c"));

    // Boot #2 ("boot-new")!
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-new",
        Arc::clone(&pty),
        Arc::clone(&chat),
        revival_cfg,
    );

    // 1. Eager terminal revival: all 8 revived, never exceeding 6 concurrent spawns!
    assert_eq!(pty.spawn_count(), 8);
    let peak = pty.peak_concurrent_spawns.load(Ordering::SeqCst);
    assert!(
        peak <= MAX_CONCURRENT_BOOT_SPAWNS,
        "peak concurrent boot spawns {peak} exceeded cap {MAX_CONCURRENT_BOOT_SPAWNS}"
    );

    // Check BootPolicy / OSC 7577 launch selection.
    let specs = pty.spawns.lock().unwrap().clone();
    let osc_spec = specs
        .iter()
        .find(|s| s.terminal_id.as_str() == "term-osc")
        .unwrap();
    assert_eq!(osc_spec.argv, vec!["nvim", "src/main.rs"]);
    assert_eq!(osc_spec.cwd, "/workspace/app/sub");

    let auto_spec = specs
        .iter()
        .find(|s| s.terminal_id.as_str() == "term-auto")
        .unwrap();
    assert_eq!(auto_spec.argv, vec!["npm", "run", "dev"]);

    let confirm_spec = specs
        .iter()
        .find(|s| s.terminal_id.as_str() == "term-confirm")
        .unwrap();
    assert!(confirm_spec.argv.is_empty());
    assert!(
        confirm_spec
            .restore_banner
            .as_deref()
            .unwrap()
            .contains("cargo watch")
    );

    // 2. Network gate was consulted and waited until ready (3 calls: false, false, true).
    assert_eq!(probe_calls.load(Ordering::SeqCst), 3);

    // 3. ONLY `working_chat` was auto-continued!
    assert_eq!(chat.spawn_count(), 1);
    let spawned_chat_spec = chat.spawns.lock().unwrap()[0].clone();
    assert_eq!(spawned_chat_spec.thread_id, working_chat.thread_id);
    assert_eq!(spawned_chat_spec.resume_session_id, working_chat.session_id);

    // Wait briefly for fake chat worker to record delivered prompts.
    thread::sleep(Duration::from_millis(50));
    let worker = chat.worker_state(&working_chat.endpoint_id).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(
        prompts.len(),
        3,
        "expected RebootContinue + 2 queued prompts"
    );
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert!(prompts[0].contains("graceful shutdown"));
    assert!(prompts[0].contains("cargo test"));
    assert!(prompts[0].contains("/workspace/app"));
    assert!(prompts[0].contains("git status"));
    assert_eq!(prompts[1], "check docs too");
    assert_eq!(prompts[2], "summarize diff");

    // 4. Verify Info + RevivalProgress + chat states in ListState.
    let mut client = connect_client(&paths, Some(0));
    let ReplyBody::Info(info) = client.call(Op::Info).unwrap().result.unwrap() else {
        panic!("expected Info");
    };
    let revival = info.revival.expect("revival status recorded");
    assert_eq!(revival.total, 11);
    assert_eq!(revival.completed, 11);
    assert_eq!(revival.failed, 0);

    let ReplyBody::State(state) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    let blocked_after = state
        .chats
        .iter()
        .find(|c| c.thread_id == blocked_chat.thread_id)
        .unwrap();
    assert_eq!(blocked_after.run_state, RunState::Idle);
    assert!(
        blocked_after
            .blocked_reason
            .as_deref()
            .unwrap()
            .contains(INTERRUPTED_APPROVAL_NOTICE)
    );

    let opt_out_after = state
        .chats
        .iter()
        .find(|c| c.thread_id == opt_out_chat.thread_id)
        .unwrap();
    assert_eq!(opt_out_after.run_state, RunState::Idle);

    // Check RevivalProgress events were emitted on Stream 0.
    let mut saw_revival_progress = false;
    while let Some(ev) = client.next_event(Duration::from_millis(50)).unwrap() {
        if matches!(ev.kind, EventKind::RevivalProgress { total: 11, .. }) {
            saw_revival_progress = true;
        }
    }
    assert!(saw_revival_progress);

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn loop_breaker_stops_second_auto_resume_on_same_turn() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let working_chat = make_chat(
        "boot-1",
        RunState::Working,
        true,
        None,
        Some("cargo build"),
        Vec::new(),
    );
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store.set_boot_id(&BootId::new("boot-1").unwrap()).unwrap();
        // No shutdown marker -> classifies as ShutdownKind::Unexpected (power loss).
        store.upsert_chat(&working_chat).unwrap();
    }

    // Reboot #1 ("boot-2"): first auto-resume is allowed (count 0 -> 1).
    let pty1 = FakePtyLauncher::new();
    let chat1 = FakeChatLauncher::new(temp.path().join("c1"));
    let daemon1 = start_test_daemon(
        paths.clone(),
        "boot-2",
        pty1,
        Arc::clone(&chat1),
        fast_revival_config(),
    );
    assert_eq!(chat1.spawn_count(), 1);
    thread::sleep(Duration::from_millis(40));
    let worker1 = chat1.worker_state(&working_chat.endpoint_id).unwrap();
    let prompts1 = worker1.received_prompts.lock().unwrap().clone();
    assert!(prompts1[0].contains("unexpected power loss"));

    // Crash/reboot again WITHOUT a new user turn (simulating a boot-looping command)!
    daemon1.simulate_crash();

    // Reboot #2 ("boot-3"): loop breaker MUST stop a second auto-resume!
    let pty2 = FakePtyLauncher::new();
    let chat2 = FakeChatLauncher::new(temp.path().join("c2"));
    let daemon2 = start_test_daemon(
        paths.clone(),
        "boot-3",
        pty2,
        Arc::clone(&chat2),
        fast_revival_config(),
    );
    assert_eq!(
        chat2.spawn_count(),
        0,
        "loop breaker must refuse a second auto-resume on the same turn"
    );

    let mut client = connect_client(&paths, None);
    let ReplyBody::State(state) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    let after = state
        .chats
        .iter()
        .find(|c| c.thread_id == working_chat.thread_id)
        .unwrap();
    assert_eq!(after.run_state, RunState::Idle);
    assert_eq!(after.auto_resume_count, 1);

    client.close();
    daemon2.shutdown(ShutdownKind::Graceful);
}

#[test]
fn handoff_fallback_runs_when_native_resume_fails_and_global_opt_out_is_respected() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let threads_dir = temp.path().join("threads");
    paths.ensure_layout().unwrap();

    let working_chat = make_chat(
        "boot-h1",
        RunState::Working,
        true,
        None,
        Some("pytest"),
        Vec::new(),
    );
    // Write a saved thread transcript so handoff fallback can quote it.
    {
        let mut writer =
            sheprd_chat_protocol::thread::file::Writer::open(&threads_dir, &working_chat.thread_id)
                .unwrap();
        let entry = sample_user_entry(1, "Fix the flaky parser test");
        writer.append(&[&entry]).unwrap();
    }
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store.set_boot_id(&BootId::new("boot-h1").unwrap()).unwrap();
        store.upsert_chat(&working_chat).unwrap();
    }

    // First verify global auto_continue_on_reboot = false suppresses auto-continue.
    let pty_off = FakePtyLauncher::new();
    let chat_off = FakeChatLauncher::new(temp.path().join("co"));
    let mut cfg_off = fast_revival_config();
    cfg_off.auto_continue_on_reboot = false;
    let daemon_off = start_test_daemon(
        paths.clone(),
        "boot-h2",
        pty_off,
        Arc::clone(&chat_off),
        cfg_off,
    );
    assert_eq!(chat_off.spawn_count(), 0);
    daemon_off.shutdown(ShutdownKind::Graceful);

    // Reset chat to Working on previous boot and test native-resume failure -> handoff fallback.
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store.upsert_chat(&working_chat).unwrap();
    }
    let pty_fb = FakePtyLauncher::new();
    let chat_fb = FakeChatLauncher::new(temp.path().join("cf"));
    chat_fb
        .fail_native_resume_once
        .store(true, Ordering::Release);
    let mut cfg_fb = fast_revival_config();
    cfg_fb.threads_dir = Some(threads_dir);
    let daemon_fb = start_test_daemon(
        paths.clone(),
        "boot-h3",
        pty_fb,
        Arc::clone(&chat_fb),
        cfg_fb,
    );

    // Two spawn calls: first with native resume_session_id (failed), second fallback without it.
    let spawns = chat_fb.spawns.lock().unwrap().clone();
    assert_eq!(spawns.len(), 2);
    assert!(spawns[0].resume_session_id.is_some());
    assert!(spawns[1].resume_session_id.is_none());

    thread::sleep(Duration::from_millis(40));
    let worker = chat_fb.worker_state(&spawns[1].endpoint_id).unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert!(prompts[0].contains("Fix the flaky parser test"));

    daemon_fb.shutdown(ShutdownKind::Graceful);
}

#[test]
fn post_welcome_resume_failure_and_missing_session_id_both_use_saved_handoff() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    let threads_dir = temp.path().join("threads");
    paths.ensure_layout().unwrap();

    // Case 1: native resume accepts socket + sends Welcome, then fails session/load.
    let post_welcome_chat = make_chat(
        "boot-pw1",
        RunState::Working,
        true,
        None,
        Some("cargo test"),
        Vec::new(),
    );
    // Case 2: working chat has no native session_id at all.
    let mut no_session_chat =
        make_chat("boot-pw1", RunState::Working, true, None, None, Vec::new());
    no_session_chat.session_id = None;

    for (chat, text) in [
        (&post_welcome_chat, "Post-welcome resume failure history"),
        (&no_session_chat, "No native session id history"),
    ] {
        let mut writer =
            sheprd_chat_protocol::thread::file::Writer::open(&threads_dir, &chat.thread_id)
                .unwrap();
        let entry = sample_user_entry(1, text);
        writer.append(&[&entry]).unwrap();
    }
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-pw1").unwrap())
            .unwrap();
        store.upsert_chat(&post_welcome_chat).unwrap();
        store.upsert_chat(&no_session_chat).unwrap();
    }

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    chat_launcher
        .fail_post_welcome_resume_once
        .store(true, Ordering::Release);
    let mut cfg = fast_revival_config();
    cfg.threads_dir = Some(threads_dir);

    let daemon = start_test_daemon(
        paths.clone(),
        "boot-pw2",
        pty,
        Arc::clone(&chat_launcher),
        cfg,
    );

    thread::sleep(Duration::from_millis(50));
    let spawns = chat_launcher.spawns.lock().unwrap().clone();
    // 2 spawns for post_welcome_chat (failed native + fallback) + 1 fresh spawn for no_session_chat.
    assert_eq!(spawns.len(), 3);

    let pw_fallback = spawns
        .iter()
        .find(|s| s.thread_id == post_welcome_chat.thread_id && s.resume_session_id.is_none())
        .unwrap();
    let pw_prompts = chat_launcher
        .worker_state(&pw_fallback.endpoint_id)
        .unwrap()
        .received_prompts
        .lock()
        .unwrap()
        .clone();
    assert!(pw_prompts[0].contains("Post-welcome resume failure history"));

    let ns_spawn = spawns
        .iter()
        .find(|s| s.thread_id == no_session_chat.thread_id)
        .unwrap();
    let ns_prompts = chat_launcher
        .worker_state(&ns_spawn.endpoint_id)
        .unwrap()
        .received_prompts
        .lock()
        .unwrap()
        .clone();
    assert!(ns_prompts[0].contains("No native session id history"));

    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn revival_does_not_resurrect_killed_terminal_or_deleted_chat() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let term = make_terminal("term-race", "boot-r1", BootPolicy::Shell, vec!["bash"]);
    let chat = make_chat("boot-r1", RunState::Working, true, None, None, Vec::new());
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store.set_boot_id(&BootId::new("boot-r1").unwrap()).unwrap();
        store.upsert_terminal(&term).unwrap();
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

    let pty = FakePtyLauncher::with_spawn_delay(Duration::from_millis(120));
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-r2").unwrap(),
        pty_launcher: pty.clone(),
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // Immediately kill the terminal and delete the chat while revival is still in flight!
    let mut client = connect_client(&paths, None);
    assert_eq!(
        client
            .call(Op::KillTerminal {
                id: term.id.clone()
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );
    assert_eq!(
        client
            .call(Op::DeleteChat {
                thread_id: chat.thread_id
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );

    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();

    // Neither the killed terminal nor the deleted chat may come back!
    let ReplyBody::State(state) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    assert!(
        state.terminals.is_empty(),
        "killed terminal was resurrected"
    );
    assert!(state.chats.is_empty(), "deleted chat was resurrected");
    if let Some(holder) = pty.holder_state(&term.id) {
        thread::sleep(Duration::from_millis(30));
        assert!(
            !holder.alive.load(Ordering::Acquire),
            "orphaned holder launched for a killed terminal must be stopped"
        );
    }

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn shutdown_wakes_network_wait_immediately_without_timeout() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let chat = make_chat("boot-nw1", RunState::Working, true, None, None, Vec::new());
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-nw1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
    }

    let revival_cfg = RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_secs(60),
        network_initial_backoff: Duration::from_secs(5),
        network_max_backoff: Duration::from_secs(5),
        network_probe: Arc::new(|| false),
        threads_dir: None,
    };

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let daemon = DaemonHandle::start(DaemonConfig {
        paths,
        boot_id: BootId::new("boot-nw2").unwrap(),
        pty_launcher: pty,
        chat_launcher,
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // Let revival enter the 5-second network backoff sleep, then shut down.
    thread::sleep(Duration::from_millis(40));
    let started = std::time::Instant::now();
    daemon.shutdown(ShutdownKind::Graceful);
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "shutdown blocked on network wait sleep for {elapsed:?}"
    );
}

#[test]
fn concurrent_wake_chat_during_reboot_recovery_preserves_worker_and_delivers_continuation() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let chat = make_chat(
        "boot-wk1",
        RunState::Working,
        true,
        None,
        Some("cargo check"),
        vec!["queued follow-up"],
    );
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-wk1").unwrap())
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
    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-wk2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // WakeChat opens the chat concurrently while reboot recovery is waiting on network!
    let mut client = connect_client(&paths, None);
    let wake_reply = client
        .call(Op::WakeChat {
            thread_id: chat.thread_id,
        })
        .unwrap();
    assert!(matches!(wake_reply.result, Ok(ReplyBody::Chat(_))));

    // Now release the network gate so revival runs against the already-woken chat.
    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();

    // Exactly ONE worker spawned (no duplicate, and never killed!), and it received
    // BOTH the RebootContinue prompt and the queued follow-up prompt!
    assert_eq!(chat_launcher.spawn_count(), 1);
    thread::sleep(Duration::from_millis(40));
    let worker = chat_launcher.worker_state(&chat.endpoint_id).unwrap();
    assert!(worker.alive.load(Ordering::Acquire));
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert_eq!(prompts[1], "queued follow-up");

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn delete_chat_during_reboot_network_wait_never_signals_stale_pre_reboot_pid() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let mut chat = make_chat(
        "boot-stale-pid-1",
        RunState::Working,
        true,
        None,
        Some("cargo check"),
        vec!["queued"],
    );
    chat.worker_pid = Some(99_999);
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-stale-pid-1").unwrap())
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
    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-stale-pid-2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // While revival is waiting on network, ListState must already show the
    // stale pre-reboot PID cleared, and DeleteChat must NEVER invoke stop_worker!
    let mut client = connect_client(&paths, None);
    let ReplyBody::State(snap) = client.call(Op::ListState).unwrap().result.unwrap() else {
        panic!("expected State");
    };
    assert_eq!(snap.chats.len(), 1);
    assert_eq!(snap.chats[0].worker_pid, None);

    assert_eq!(
        client
            .call(Op::DeleteChat {
                thread_id: chat.thread_id,
            })
            .unwrap()
            .result,
        Ok(ReplyBody::Ok)
    );
    assert_eq!(
        chat_launcher.stop_call_count(),
        0,
        "DeleteChat must never signal a stale pre-reboot PID"
    );

    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();
    assert_eq!(chat_launcher.spawn_count(), 0);
    assert_eq!(chat_launcher.stop_call_count(), 0);

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn failed_wake_chat_resume_during_reboot_falls_back_to_saved_handoff() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();
    let threads_dir = temp.path().join("threads");

    let chat = make_chat(
        "boot-wake-fail-1",
        RunState::Working,
        true,
        Some("expired-wake-session"),
        Some("cargo test"),
        vec!["after wake fallback"],
    );
    {
        let mut writer =
            sheprd_chat_protocol::thread::file::Writer::open(&threads_dir, &chat.thread_id)
                .unwrap();
        let entry = sample_user_entry(1, "Saved context from wake-chat fallback test");
        writer.append(&[&entry]).unwrap();
    }
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-wake-fail-1").unwrap())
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
        threads_dir: Some(threads_dir),
    };

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    chat_launcher
        .fail_post_welcome_resume_once
        .store(true, Ordering::Release);

    let mut daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-wake-fail-2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // WakeChat spawns a native-resume worker whose post-Welcome session/load fails!
    let mut client = connect_client(&paths, None);
    let wake_reply = client
        .call(Op::WakeChat {
            thread_id: chat.thread_id,
        })
        .unwrap();
    assert!(matches!(wake_reply.result, Ok(ReplyBody::Chat(_))));

    // Release network gate: revival must wait for the failed worker to settle,
    // stop it, and launch a fresh fallback worker with saved handoff history!
    net_ready.store(true, Ordering::Release);
    daemon.wait_for_revival();

    let spawns = chat_launcher.spawns.lock().unwrap().clone();
    assert!(
        spawns.len() >= 2,
        "expected failed WakeChat resume followed by fresh handoff fallback spawn, got {}",
        spawns.len()
    );
    let fallback_spec = spawns.last().unwrap().clone();
    assert_eq!(fallback_spec.resume_session_id, None);
    thread::sleep(Duration::from_millis(40));
    let worker = chat_launcher
        .worker_state(&fallback_spec.endpoint_id)
        .unwrap();
    let prompts = worker.received_prompts.lock().unwrap().clone();
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].contains("[Sheprd RebootContinue]"));
    assert!(
        prompts[0].contains("Saved context from wake-chat fallback test"),
        "expected saved handoff history in fallback prompt, got: {}",
        prompts[0]
    );
    assert_eq!(prompts[1], "after wake fallback");

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}

#[test]
fn shutdown_during_opening_wake_chat_leaves_worker_alive_without_fallback() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let chat = make_chat(
        "boot-sd-open-1",
        RunState::Working,
        true,
        Some("opening-session"),
        None,
        Vec::new(),
    );
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-sd-open-1").unwrap())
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
    chat_launcher
        .stay_starting_once
        .store(true, Ordering::Release);

    let daemon = DaemonHandle::start(DaemonConfig {
        paths: paths.clone(),
        boot_id: BootId::new("boot-sd-open-2").unwrap(),
        pty_launcher: pty,
        chat_launcher: chat_launcher.clone(),
        revival: revival_cfg,
        in_process: true,
    })
    .unwrap();

    // WakeChat opens the chat, whose worker stays in Status::Starting.
    let mut client = connect_client(&paths, None);
    let wake = client
        .call(Op::WakeChat {
            thread_id: chat.thread_id,
        })
        .unwrap();
    assert!(matches!(wake.result, Ok(ReplyBody::Chat(_))));
    assert_eq!(chat_launcher.spawn_count(), 1);

    // Let revival enter `wait_until_settled`, then gracefully shut down the daemon.
    net_ready.store(true, Ordering::Release);
    thread::sleep(Duration::from_millis(40));
    let started = std::time::Instant::now();
    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown should return promptly without launching a fallback worker"
    );

    // The healthy opening detached worker MUST stay alive with 0 stops and 0 fallback spawns!
    assert_eq!(chat_launcher.spawn_count(), 1);
    assert_eq!(chat_launcher.stop_call_count(), 0);
    let worker = chat_launcher.worker_state(&chat.endpoint_id).unwrap();
    assert!(worker.alive.load(Ordering::Acquire));
}
