//! Regression tests for durable chat recovery prompt delivery, replacement
//! handoff preservation, QueueFull deferral, and `--no-auto-continue` opt-out.

use super::*;

use std::time::Instant;

use sheprd_daemon::{
    protocol::{Agent, ChatRecord, EndpointId, Op, ReplyBody, RunState, ShutdownKind, ThreadId},
    store::Store,
};

#[test]
fn replacement_worker_after_partial_delivery_still_receives_handoff_and_remaining_tasks() {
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

#[test]
fn deferred_flush_respects_no_auto_continue_opt_out() {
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
        session_id: Some("sess-optout".to_owned()),
        title: Some("Opted-out daemon".to_owned()),
        run_state: RunState::Idle,
        blocked_reason: None,
        last_tool: None,
        auto_continue: true,
        auto_resume_turn_id: Some(format!("interrupted-{thread_id}")),
        auto_resume_count: 1,
        queued_prompts: Vec::new(),
        last_boot_id: Some(BootId::new("boot-opt1").unwrap()),
        worker_pid: None,
        archived: false,
        updated_at: 1,
    };
    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-opt1").unwrap())
            .unwrap();
        store.upsert_chat(&chat).unwrap();
        crate::daemon::recovery_queue::mark_claimed(
            &store,
            thread_id,
            &["must not auto-run under --no-auto-continue".to_owned()],
        );
    }

    let pty = FakePtyLauncher::new();
    let chat_launcher = FakeChatLauncher::new(temp.path().join("c"));
    let mut cfg = fast_revival_config();
    cfg.auto_continue_on_reboot = false;
    let daemon = start_test_daemon(
        paths.clone(),
        "boot-opt1",
        pty,
        Arc::clone(&chat_launcher),
        cfg,
    );

    // Waking the chat attaches a live Idle worker, which must NOT trigger a
    // deferred recovery flush when `--no-auto-continue` is set.
    let mut client = connect_client(&paths, None);
    let ReplyBody::Chat(_) = client
        .call(Op::WakeChat { thread_id })
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    thread::sleep(Duration::from_millis(60));
    let worker = chat_launcher.worker_state(&endpoint_id).unwrap();
    assert!(
        worker.received_prompts.lock().unwrap().is_empty(),
        "deferred recovery flush must not fire when auto_continue_on_reboot is false"
    );

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}
