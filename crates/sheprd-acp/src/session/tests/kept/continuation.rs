use super::*;

#[test]
fn continuation_fence_rejects_writes_until_abort_and_survives_restore() {
    use sheprd_chat_protocol::continuation::{self, Fence};
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "first");
    h.respond(turn, json!({"stopReason":"end_turn"}));
    let last = h.transcript().last_entry_id().unwrap();
    let job = Uuid::new_v4();
    let lock = Command::SyncHandoff {
        thread: id,
        locked: true,
    };
    h.command(1, lock.clone());
    assert!(!h.transcript().read_only);
    continuation::store(dir.path(), id, Some(&Fence::Preparing { job, last })).unwrap();
    h.command(1, lock);
    assert!(h.transcript().read_only);
    h.command(
        2,
        Command::SyncHandoff {
            thread: id,
            locked: false,
        },
    );
    h.command(
        2,
        Command::Prompt {
            text: "blocked".into(),
            attachments: vec![],
            origin: None,
        },
    );
    assert!(h.transcript().read_only);
    assert!(h.transcript().queued.is_empty());
    assert_eq!(h.transcript().last_entry_id(), Some(last));
    continuation::store(dir.path(), id, None).unwrap();
    h.command(
        1,
        Command::SyncHandoff {
            thread: id,
            locked: false,
        },
    );
    assert!(!h.transcript().read_only);
    continuation::store(
        dir.path(),
        id,
        Some(&Fence::Moved {
            job,
            target: "server".into(),
            pane: "core:test".into(),
            confirmed: false,
        }),
    )
    .unwrap();
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    assert!(h.transcript().read_only);
    h.command(
        1,
        Command::SyncHandoff {
            thread: id,
            locked: false,
        },
    );
    assert!(h.transcript().read_only);
}

#[test]
fn continuation_arrives_locked_and_quotes_text_only_on_the_next_prompt() {
    use sheprd_chat_protocol::continuation::{self, Fence};
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let job = Uuid::new_v4();
    let history = vec![user_entry(3, "prior text")];
    continuation::store(
        dir.path(),
        id,
        Some(&Fence::Receiving {
            job,
            history: history.clone(),
        }),
    )
    .unwrap();
    let mut h = kept(dir.path(), id, None);
    assert!(h.transcript().read_only);
    assert!(!h.transcript().auto_accept);
    assert!(!h.sent().iter().any(|v| v["method"] == "session/prompt"));
    continuation::store(dir.path(), id, Some(&Fence::Arrived { job, history })).unwrap();
    h.command(
        1,
        Command::SyncHandoff {
            thread: id,
            locked: false,
        },
    );
    assert!(!h.transcript().read_only);
    drop(h);
    let mut h = kept(dir.path(), id, None);
    assert!(!h.transcript().read_only);
    let outbox = h.agent.clone();
    let (turn, blocks) = sent_prompt(&mut h, &outbox, "next task");
    assert!(blocks.join("").contains("prior text"));
    assert!(matches!(
        continuation::read(dir.path(), id).unwrap(),
        Some(Fence::Arrived { job: pending, .. }) if pending == job
    ));
    h.respond(turn, json!({"stopReason":"end_turn"}));
    assert!(continuation::read(dir.path(), id).unwrap().is_none());
    let (_, later) = sent_prompt(&mut h, &outbox, "later");
    assert!(!later.join("").contains("prior text"));
}

#[test]
fn continuation_retries_the_reviewed_quote_after_rejection_and_restart() {
    use sheprd_chat_protocol::continuation::{self, Fence};
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let job = Uuid::new_v4();
    let history = vec![user_entry(3, "reviewed excerpt")];
    continuation::store(dir.path(), id, Some(&Fence::Arrived { job, history })).unwrap();
    let mut h = kept(dir.path(), id, None);
    let outbox = h.agent.clone();
    let (turn, first) = sent_prompt(&mut h, &outbox, "first attempt");
    assert!(first[0].contains("reviewed excerpt"));
    h.fail(turn, wire::Error::auth_required());
    drop(h);

    let mut h = kept(dir.path(), id, Some("s1"));
    let outbox = h.agent.clone();
    h.update(json!({"sessionUpdate": "available_commands_update",
        "availableCommands": [{"name": "review", "description": "Review"}]}));
    let (command, blocks) = sent_prompt(&mut h, &outbox, "/review");
    assert_eq!(blocks, ["/review"]);
    h.respond(command, json!({"stopReason": "end_turn"}));
    let (turn, retry) = sent_prompt(&mut h, &outbox, "try again");
    assert!(retry[0].contains("| User: reviewed excerpt"));
    assert!(!retry[0].contains("first attempt"));
    h.respond(turn, json!({"stopReason": "cancelled"}));
    let (_, interrupted) = sent_prompt(&mut h, &outbox, "interrupted");
    assert_eq!(interrupted[0], retry[0]);
    drop(h); // ACP stops before a response arrives.

    let mut h = kept(dir.path(), id, Some("s1"));
    let outbox = h.agent.clone();
    let (turn, retry) = sent_prompt(&mut h, &outbox, "finish");
    assert!(retry[0].contains("| User: reviewed excerpt"));
    assert!(!retry[0].contains("interrupted"));
    h.respond(turn, json!({"stopReason": "end_turn"}));
    assert!(continuation::read(dir.path(), id).unwrap().is_none());
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    let outbox = h.agent.clone();
    let (_, later) = sent_prompt(&mut h, &outbox, "later");
    assert!(!later.join("").contains("reviewed excerpt"));
}

#[test]
fn continuation_restarts_an_agent_that_exited_before_acknowledgement() {
    use crate::session::tests::threads::start;
    use sheprd_chat_protocol::continuation::{self, Fence};
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let arrival = Fence::Arrived {
        job: Uuid::new_v4(),
        history: vec![user_entry(3, "reviewed excerpt")],
    };
    continuation::store(dir.path(), id, Some(&arrival)).unwrap();
    let mut h = kept(dir.path(), id, None);
    prompt(&mut h, 1, "first attempt");
    h.input(Input::AgentExited {
        code: Some(1),
        harness: HarnessId(0),
        stderr: Vec::new(),
    });
    h.command(1, Command::Restart);
    let (outbox, open) = start(&mut h, 1, json!({"loadSession": true}));
    assert_eq!(open["method"], "session/new");
    respond_as(
        &mut h,
        1,
        open["id"].as_i64().unwrap(),
        json!({"sessionId": "s2"}),
    );
    let (turn, blocks) = sent_prompt(&mut h, &outbox, "retry");
    assert!(blocks[0].contains("reviewed excerpt"));
    respond_as(&mut h, 1, turn, json!({"stopReason": "max_tokens"}));
    assert!(continuation::read(dir.path(), id).unwrap().is_none());
}

#[test]
fn continuation_rechecks_the_active_turn_and_revision_on_the_writer() {
    use sheprd_chat_protocol::continuation::{self, Fence};
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "in progress");
    let job = Uuid::new_v4();
    let last = h.transcript().last_entry_id().unwrap();
    let lock = Command::SyncHandoff {
        thread: id,
        locked: true,
    };
    continuation::store(dir.path(), id, Some(&Fence::Preparing { job, last })).unwrap();
    h.command(1, lock.clone());
    assert!(!h.transcript().read_only);
    h.respond(turn, json!({"stopReason":"end_turn"}));
    continuation::store(
        dir.path(),
        id,
        Some(&Fence::Preparing {
            job,
            last: EntryId(999),
        }),
    )
    .unwrap();
    h.command(1, lock);
    assert!(!h.transcript().read_only);
    let mut pending = h.transcript().clone();
    assert!(continuation::idle(&pending));
    pending.queued.push(Queued {
        id: CommandId::random(),
        text: "later".into(),
        edit_token: None,
        guest: None,
        held: true,
        steered: false,
        attachments: Vec::new(),
    });
    assert!(!continuation::idle(&pending));
}
