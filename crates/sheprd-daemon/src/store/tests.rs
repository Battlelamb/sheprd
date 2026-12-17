use sheprd_backend::ResumeCommand;
use sheprd_chat_protocol::{Agent, EndpointId};
use sheprd_session::spaces::Workspace;

use super::*;
use crate::protocol::{BootPolicy, ReplyBody};

fn sample_terminal(id: &str, boot: Option<&str>, closed: bool) -> TerminalRecord {
    TerminalRecord {
        id: TerminalId::new(id).unwrap(),
        workspace_id: Some("space-1".into()),
        label: Some(format!("label-{id}")),
        labels: std::collections::BTreeMap::from([("sheprd.archive".into(), "/repo/wt".into())]),
        cwd: "/work/repo".into(),
        argv: vec!["zsh".into()],
        env: vec![("TERM".into(), "xterm-256color".into())],
        cols: 120,
        rows: 40,
        title: Some("zsh".into()),
        foreground: None,
        reporter: None,
        osc7577: Some(ResumeCommand {
            argv: vec!["vim".into(), "src/main.rs".into()],
            cwd: Some("/work/repo".into()),
            pid: 777,
            time: 1_700_000_001,
        }),
        boot_policy: BootPolicy::Shell,
        run_state: RunState::Running,
        last_boot_id: boot.map(|b| BootId::new(b).unwrap()),
        holder_pid: Some(1234),
        exit_code: None,
        updated_at: 100,
        closed,
    }
}

fn sample_chat(boot: Option<&str>, run_state: RunState, auto_continue: bool) -> ChatRecord {
    ChatRecord {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
        workspace_id: Some("space-1".into()),
        cwd: "/work/repo".into(),
        agent: Agent::Claude,
        adapter: 1,
        session_id: Some("sess-abc".into()),
        title: Some("Fix tests".into()),
        run_state,
        blocked_reason: (run_state == RunState::Blocked).then(|| "permission".into()),
        last_tool: Some("bash".into()),
        auto_continue,
        auto_resume_turn_id: None,
        auto_resume_count: 0,
        queued_prompts: Vec::new(),
        last_boot_id: boot.map(|b| BootId::new(b).unwrap()),
        worker_pid: Some(4321),
        archived: false,
        updated_at: 200,
    }
}

#[test]
fn open_on_disk_enables_wal_and_rejects_newer_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("daemon").join("state.db");

    let mut store = Store::open(&db).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let mode: String = store
        .connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert!(mode.eq_ignore_ascii_case("wal"));

    let boot = BootId::new("boot-1").unwrap();
    store.set_boot_id(&boot).unwrap();
    store.record_graceful_shutdown(1_700_000_999).unwrap();
    store.wal_checkpoint_truncate().unwrap();
    drop(store);

    // Reopen and verify persistence
    let reopened = Store::open(&db).unwrap();
    assert_eq!(reopened.boot_id().unwrap(), Some(boot));
    assert_eq!(
        reopened.last_shutdown().unwrap(),
        Some((ShutdownKind::Graceful, 1_700_000_999))
    );

    // Bump user_version beyond supported and confirm rejection
    reopened
        .connection
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(reopened);

    assert!(matches!(
        Store::open(&db),
        Err(Error::NewerSchema {
            found,
            known: SCHEMA_VERSION,
        }) if found == SCHEMA_VERSION + 1
    ));
}

#[test]
fn meta_shutdown_and_spaces_edits_persist() {
    let mut store = Store::open_in_memory().unwrap();
    assert_eq!(store.last_shutdown().unwrap(), None);

    store.record_shutdown(ShutdownKind::Upgrade, 555).unwrap();
    assert_eq!(
        store.last_shutdown().unwrap(),
        Some((ShutdownKind::Upgrade, 555))
    );
    store.clear_shutdown_marker().unwrap();
    assert_eq!(store.last_shutdown().unwrap(), None);

    let (ver, spaces) = store.load_spaces().unwrap();
    assert_eq!(ver, 0);
    assert!(spaces.workspaces().is_empty());

    let (ver, spaces) = store
        .apply_spaces_edits(vec![Edit::KeepWorkspace(Workspace {
            id: "space-1".into(),
            label: "Sheprd".into(),
            custom: true,
            cwd: "/work/sheprd".into(),
        })])
        .unwrap();
    assert_eq!(ver, 1);
    assert_eq!(spaces.workspaces().len(), 1);
    assert_eq!(spaces.workspaces()[0].id, "space-1");

    // A rejected edit leaves stored spaces untouched
    let err = store.apply_spaces_edits(vec![Edit::KeepWorkspace(Workspace {
        id: "space-1".into(),
        label: "Duplicate".into(),
        custom: true,
        cwd: "/work/sheprd".into(),
    })]);
    assert!(err.is_err());
    let (ver_after, _) = store.load_spaces().unwrap();
    assert_eq!(ver_after, 1);
}

#[test]
fn terminal_crud_and_boot_revival_queries() {
    let store = Store::open_in_memory().unwrap();
    let boot_a = BootId::new("boot-a").unwrap();
    let boot_b = BootId::new("boot-b").unwrap();

    let t_same = sample_terminal("t-same", Some("boot-a"), false);
    let t_old = sample_terminal("t-old", Some("boot-old"), false);
    let t_none = sample_terminal("t-none", None, false);
    let t_closed = sample_terminal("t-closed", Some("boot-old"), true);

    for t in [&t_same, &t_old, &t_none, &t_closed] {
        store.upsert_terminal(t).unwrap();
    }

    assert_eq!(
        store.get_terminal(&t_same.id).unwrap(),
        Some(t_same.clone())
    );
    assert_eq!(store.list_terminals(false).unwrap().len(), 3);
    assert_eq!(store.list_terminals(true).unwrap().len(), 4);

    // On boot_a: only t-same is on this boot; t-old and t-none are from other boots.
    let same = store.terminals_on_boot(&boot_a).unwrap();
    assert_eq!(same.len(), 1);
    assert_eq!(same[0].id, t_same.id);

    let other_from_a = store.terminals_from_other_boot(&boot_a).unwrap();
    let other_ids: Vec<&str> = other_from_a.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(other_ids, vec!["t-none", "t-old"]);

    // After reboot to boot_b: all 3 open terminals are from another boot.
    assert_eq!(store.terminals_on_boot(&boot_b).unwrap().len(), 0);
    assert_eq!(store.terminals_from_other_boot(&boot_b).unwrap().len(), 3);

    // Mark t_same closed
    assert!(
        store
            .mark_terminal_closed(&t_same.id, Some(0), 500)
            .unwrap()
    );
    let reloaded = store.get_terminal(&t_same.id).unwrap().unwrap();
    assert!(reloaded.closed);
    assert_eq!(reloaded.run_state, RunState::Exited);
    assert_eq!(reloaded.exit_code, Some(0));
    assert_eq!(reloaded.holder_pid, None);
    assert_eq!(store.terminals_from_other_boot(&boot_b).unwrap().len(), 2);
}

#[test]
fn chat_revival_and_loop_breaker_safety_rails() {
    let mut store = Store::open_in_memory().unwrap();
    let boot_new = BootId::new("boot-new").unwrap();

    // Working chat from old boot -> eligible
    let working = sample_chat(Some("boot-old"), RunState::Working, true);
    // Idle chat with queued prompt from old boot -> eligible
    let mut queued = sample_chat(Some("boot-old"), RunState::Idle, true);
    queued.queued_prompts = vec!["please continue".into()];
    // Blocked chat from old boot -> MUST NEVER auto-continue
    let mut blocked = sample_chat(Some("boot-old"), RunState::Blocked, true);
    blocked.queued_prompts = vec!["queued while blocked".into()];
    // Working chat with auto_continue disabled -> ineligible
    let opted_out = sample_chat(Some("boot-old"), RunState::Working, false);
    // Idle chat with no queued prompts -> ineligible
    let idle = sample_chat(Some("boot-old"), RunState::Idle, true);
    // Working chat already on current boot -> same boot, not reboot-revival
    let same_boot = sample_chat(Some("boot-new"), RunState::Working, true);

    for chat in [&working, &queued, &blocked, &opted_out, &idle, &same_boot] {
        store.upsert_chat(chat).unwrap();
    }

    assert_eq!(store.chats_on_boot(&boot_new).unwrap().len(), 1);
    assert_eq!(store.chats_from_other_boot(&boot_new).unwrap().len(), 5);

    let eligible = store.chats_eligible_for_auto_continue(&boot_new).unwrap();
    let eligible_ids: Vec<ThreadId> = eligible.iter().map(|c| c.thread_id).collect();
    assert_eq!(eligible_ids.len(), 2);
    assert!(eligible_ids.contains(&working.thread_id));
    assert!(eligible_ids.contains(&queued.thread_id));
    assert!(!eligible_ids.contains(&blocked.thread_id));
    assert!(!eligible_ids.contains(&opted_out.thread_id));

    // Loop breaker: blocked chat cannot claim auto-resume
    assert!(
        !store
            .try_claim_auto_resume(&blocked.thread_id, "turn-1", 1000)
            .unwrap()
    );
    // Opted-out chat cannot claim auto-resume
    assert!(
        !store
            .try_claim_auto_resume(&opted_out.thread_id, "turn-1", 1000)
            .unwrap()
    );

    // Working chat can claim auto-resume ONCE for turn-1
    assert!(
        store
            .try_claim_auto_resume(&working.thread_id, "turn-1", 1000)
            .unwrap()
    );
    let claimed = store.get_chat(&working.thread_id).unwrap().unwrap();
    assert_eq!(claimed.run_state, RunState::Resuming);
    assert_eq!(claimed.auto_resume_turn_id.as_deref(), Some("turn-1"));
    assert_eq!(claimed.auto_resume_count, 1);

    // Second reboot on the SAME turn MUST trip the loop breaker
    assert!(
        !store
            .try_claim_auto_resume(&working.thread_id, "turn-1", 2000)
            .unwrap()
    );

    // Once user sends a new prompt, loop breaker resets
    assert!(
        store
            .reset_auto_resume_for_new_turn(&working.thread_id, Some("turn-2"), 3000)
            .unwrap()
    );
    assert!(
        store
            .try_claim_auto_resume(&working.thread_id, "turn-2", 4000)
            .unwrap()
    );
}

#[test]
fn command_receipts_enforce_idempotency_and_bounded_retention() {
    let mut store = Store::open_in_memory().unwrap();
    let total = MAX_COMMAND_RECEIPTS + 50;
    let mut ids = Vec::with_capacity(total);

    for i in 0..total {
        let id = CommandId::random();
        ids.push(id);
        let reply = Reply {
            id,
            seq: i as u64,
            result: Ok(ReplyBody::Pong),
        };
        store
            .record_receipt(&reply, 1_700_000_000 + i as i64)
            .unwrap();
    }

    assert_eq!(store.receipt_count().unwrap(), MAX_COMMAND_RECEIPTS);

    // Oldest 50 were pruned
    for evicted in &ids[..50] {
        assert_eq!(store.get_receipt(evicted).unwrap(), None);
    }
    // Newest MAX_COMMAND_RECEIPTS are retained with exact reply payload
    let latest_id = ids[total - 1];
    let latest = store.get_receipt(&latest_id).unwrap().unwrap();
    assert_eq!(latest.seq, (total - 1) as u64);
    assert_eq!(latest.result, Ok(ReplyBody::Pong));

    // Re-recording the same command_id preserves the original receipt (idempotent)
    let overwrite_attempt = Reply {
        id: latest_id,
        seq: 999_999,
        result: Ok(ReplyBody::Ok),
    };
    store.record_receipt(&overwrite_attempt, 9_999_999).unwrap();
    let still_original = store.get_receipt(&latest_id).unwrap().unwrap();
    assert_eq!(still_original.seq, (total - 1) as u64);
    assert_eq!(still_original.result, Ok(ReplyBody::Pong));
}
