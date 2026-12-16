use super::*;

use sheprd_chat_protocol::Command as ChatCommand;
use sheprd_daemon::{
    protocol::{
        Agent, ChatRecord, CommandId, EndpointId, Op, ReplyBody, RpcErrorCode, RunState,
        ShutdownKind, ThreadId,
    },
    store::Store,
};

#[test]
fn crash_retry_of_create_chat_before_receipt_reuses_durable_claim_without_duplicate() {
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
            continue_from: None,
            find_file: None,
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
                resume_session_id: None,
                continue_from: None,
                find_file: None,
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
fn crash_retry_after_spawn_before_settings_and_prompt_delivers_task_and_keeps_pid() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let cmd_id = CommandId::random();
    let orig_thread = ThreadId::random();
    let orig_endpoint = EndpointId::random();

    // Simulate a crash right AFTER worker spawn, BEFORE remaining settings,
    // initial prompt, or the SQLite `chats` row were written!
    let spawned = chat
        .spawn(&SpawnChatSpec {
            thread_id: orig_thread,
            endpoint_id: orig_endpoint.clone(),
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            resume_session_id: None,
            continue_from: None,
            find_file: None,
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
                resume_session_id: None,
                continue_from: None,
                find_file: None,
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

#[test]
fn recovered_finished_chat_stays_idle_and_failed_create_stops_worker() {
    let temp = short_tempdir();
    let paths = DaemonPaths::from_root(temp.path().join("d"));
    paths.ensure_layout().unwrap();

    let pty = FakePtyLauncher::new();
    let chat = FakeChatLauncher::new(temp.path().join("c"));
    let cmd_id = CommandId::random();
    let orig_thread = ThreadId::random();
    let orig_endpoint = EndpointId::random();

    // Seed a worker that already accepted and finished the initial prompt
    // (Status::Idle + existing User entry) before the daemon crashed.
    let spawned = chat
        .spawn(&SpawnChatSpec {
            thread_id: orig_thread,
            endpoint_id: orig_endpoint.clone(),
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            resume_session_id: None,
            continue_from: None,
            find_file: None,
            title: None,
        })
        .unwrap();
    let expected_pid = spawned.pid.unwrap();
    drop(spawned);
    chat.worker_state(&orig_endpoint)
        .unwrap()
        .entries
        .lock()
        .unwrap()
        .push(sample_user_entry(1, "already done"));

    {
        let store = Store::open(&paths.db_path()).unwrap();
        store
            .set_boot_id(&BootId::new("boot-idle-rec").unwrap())
            .unwrap();
        let pending_json = serde_json::json!({
            cmd_id.0.to_string(): {
                "kind": "chat",
                "thread_id": orig_thread,
                "endpoint_id": orig_endpoint,
                "worker_pid": expected_pid,
                "boot_id": "boot-idle-rec",
                "auto_accept_acked": true,
                "mode_acked": true,
                "model_acked": true,
                "prompt_acked": false,
            }
        })
        .to_string();
        store.set_meta("pending_creates", &pending_json).unwrap();
    }

    let daemon = start_test_daemon(
        paths.clone(),
        "boot-idle-rec",
        pty,
        Arc::clone(&chat),
        fast_revival_config(),
    );
    let mut client = connect_client(&paths, None);

    // Retrying CreateChat preserves Idle (never forces Working) and skips duplicate prompt.
    let ReplyBody::Chat(recovered) = client
        .call_with_id(
            cmd_id,
            Op::CreateChat {
                workspace_id: None,
                cwd: "/tmp".to_owned(),
                agent: Agent::Claude,
                model: None,
                mode: None,
                auto_accept: false,
                prompt: Some("already done".to_owned()),
                title: None,
                resume_session_id: None,
                continue_from: None,
                find_file: None,
            },
        )
        .unwrap()
        .result
        .unwrap()
    else {
        panic!("expected Chat");
    };
    assert_eq!(recovered.run_state, RunState::Idle);
    assert!(
        chat.worker_state(&orig_endpoint)
            .unwrap()
            .received_prompts
            .lock()
            .unwrap()
            .is_empty()
    );

    // Blank prompt is rejected upfront before spawning any worker.
    let spawns_before = chat.spawn_count();
    let blank_err = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: Some("   ".to_owned()),
            title: None,
            resume_session_id: None,
            continue_from: None,
            find_file: None,
        })
        .unwrap()
        .result
        .unwrap_err();
    assert_eq!(blank_err.code, RpcErrorCode::InvalidRequest);
    assert_eq!(chat.spawn_count(), spawns_before);

    // Oversized prompt is also rejected upfront before spawning any worker.
    let oversized_err = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: Some("x".repeat(sheprd_chat_protocol::MAX_PROMPT_SIZE + 1)),
            title: None,
            resume_session_id: None,
            continue_from: None,
            find_file: None,
        })
        .unwrap()
        .result
        .unwrap_err();
    assert_eq!(oversized_err.code, RpcErrorCode::InvalidRequest);
    assert_eq!(chat.spawn_count(), spawns_before);

    // If a worker rejects the initial prompt after spawn, CreateChat stops the
    // unregistered worker instead of leaving an orphan running.
    chat.reject_prompt_once.store(true, Ordering::Release);
    let rejected_err = client
        .call(Op::CreateChat {
            workspace_id: None,
            cwd: "/tmp".to_owned(),
            agent: Agent::Claude,
            model: None,
            mode: None,
            auto_accept: false,
            prompt: Some("rejected task".to_owned()),
            title: None,
            resume_session_id: None,
            continue_from: None,
            find_file: None,
        })
        .unwrap()
        .result
        .unwrap_err();
    assert_eq!(rejected_err.code, RpcErrorCode::Unavailable);
    assert_eq!(chat.stop_call_count(), 1);
    let orphaned_endpoint = chat
        .spawns
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .endpoint_id
        .clone();
    assert!(
        !chat
            .worker_state(&orphaned_endpoint)
            .unwrap()
            .alive
            .load(Ordering::Acquire),
        "failed CreateChat must stop the unregistered worker"
    );

    client.close();
    daemon.shutdown(ShutdownKind::Graceful);
}
