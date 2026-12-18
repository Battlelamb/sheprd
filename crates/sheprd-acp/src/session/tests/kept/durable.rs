use super::*;
use sheprd_chat_protocol::{Attachment, Device, Via};

fn typed(text: &str) -> Command {
    Command::Prompt {
        origin: None,
        attachments: vec![],
        text: text.into(),
    }
}

fn retry(chat: &mut Harness, id: CommandId, command: Command) {
    let messages = chat.subscribe(17, true, None);
    chat.input(Input::Command {
        conn: ConnId(17),
        id,
        command,
    });
    assert!(
        drain(&messages)
            .iter()
            .any(|m| matches!(m, ServerMessage::Ack { id: ack, rejected: None } if *ack == id))
    );
    chat.input(Input::Detach(ConnId(17)));
}

#[test]
fn restart_holds_uncertain_and_waiting_in_order_until_explicit_send() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let first = h.command(1, typed("one"));
    let second = h.command(1, typed("two"));
    let third = h.command(1, typed("three"));
    assert_eq!(h.prompts.borrow().len(), 1);
    drop(h);

    let mut h = kept(dir.path(), id, Some("s1"));
    let rows = &h.transcript().queued;
    assert_eq!(
        rows.iter().map(|q| q.id).collect::<Vec<_>>(),
        [first, second, third]
    );
    assert!(rows.iter().all(|q| q.held && !q.steered));
    assert!(
        h.notices()
            .iter()
            .any(|(_, s)| s.contains("already have acted"))
    );
    retry(&mut h, first, typed("one"));
    assert!(h.prompts.borrow().is_empty());
    assert!(h.sent().is_empty());
    let withdrawn = h.command(1, Command::Unqueue { id: first });
    let send = h.command(1, Command::SendNow { id: second });
    let turn = h.last_request("session/prompt")["id"].as_i64().unwrap();
    h.respond(turn, json!({"stopReason":"end_turn"}));
    assert_eq!(*h.prompts.borrow(), ["two"]);
    drop(h);

    let mut h = kept(dir.path(), id, Some("s1"));
    retry(&mut h, withdrawn, Command::Unqueue { id: first });
    retry(&mut h, send, Command::SendNow { id: second });
    retry(&mut h, second, typed("two"));
    assert!(h.prompts.borrow().is_empty());
    assert_eq!(h.transcript().queued.len(), 1);
    assert_eq!(h.transcript().queued[0].id, third);
}

#[test]
fn edits_origins_and_cancellation_survive_and_missing_files_never_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "first");
    let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let attachment = Attachment {
        path: file.path().to_str().unwrap().into(),
    };
    let origin = Origin::new(Device::PhoneApp, Via::Lan);
    let target = h.command(
        1,
        Command::Prompt {
            text: "old".into(),
            origin: Some(origin.clone()),
            attachments: vec![attachment.clone()],
        },
    );
    let token = h.transcript().queued[0].edit_token.unwrap();
    let edit = Command::EditQueued {
        id: target,
        edit_token: token,
        text: "updated".into(),
        keep: vec![0],
        attachments: vec![],
    };
    let receipt = h.command(1, edit.clone());
    let cancel = h.command(1, Command::Cancel);
    h.respond(turn, json!({"stopReason":"cancelled"}));
    drop(h);
    drop(file);

    let mut h = kept(dir.path(), id, Some("s1"));
    retry(&mut h, receipt, edit);
    retry(&mut h, cancel, Command::Cancel);
    let row = &h.transcript().queued[0];
    assert!(row.held);
    assert_eq!(row.text, "updated");
    assert_eq!(row.attachments, [attachment]);
    assert_ne!(row.edit_token, Some(token));
    assert_eq!(h.session.queued_origin(row), Some(origin));
    let edit_token = row.edit_token.unwrap();
    h.command(1, Command::SendNow { id: target });
    assert_eq!(
        h.session.handled.back().unwrap().1,
        Some(Rejection::UnknownFile)
    );
    assert!(h.prompts.borrow().is_empty());
    h.command(
        1,
        Command::EditQueued {
            id: target,
            edit_token,
            text: "fixed".into(),
            keep: vec![],
            attachments: vec![],
        },
    );
    h.command(1, Command::SendNow { id: target });
    assert_eq!(*h.prompts.borrow(), ["fixed"]);
}

#[test]
fn normal_fifo_advances_once_and_an_interrupted_steer_needs_review() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "first");
    let second = h.command(1, typed("second"));
    let third = h.command(1, typed("third"));
    h.respond(turn, json!({"stopReason":"end_turn"}));
    assert_eq!(*h.prompts.borrow(), ["first", "second"]);
    h.session.can_steer = true;
    let send = h.command(1, Command::SendNow { id: third });
    assert!(h.transcript().queued[0].steered);
    drop(h);

    let mut h = kept(dir.path(), id, Some("s1"));
    retry(&mut h, send, Command::SendNow { id: third });
    assert!(h.prompts.borrow().is_empty());
    let rows = &h.transcript().queued;
    assert_eq!(
        rows.iter().map(|q| q.id).collect::<Vec<_>>(),
        [second, third]
    );
    assert!(rows.iter().all(|q| q.held && !q.steered));
}

#[test]
fn unreadable_or_unwritable_journal_never_acknowledges_or_dispatches_new_work() {
    for corrupt in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let id = ThreadId::random();
        let path = dir.path().join(format!("{id}.turns"));
        if corrupt {
            std::fs::write(&path, b"{").unwrap();
        }
        let mut h = kept(dir.path(), id, None);
        if !corrupt {
            std::fs::create_dir(&path).unwrap();
        }
        h.command(1, typed("must not run"));
        assert_eq!(
            h.session.handled.back().unwrap().1,
            Some(Rejection::NotReady)
        );
        assert!(h.prompts.borrow().is_empty());
        assert!(h.transcript().queued.is_empty());
        if corrupt {
            assert_eq!(std::fs::read(path).unwrap(), b"{");
        }
    }
}

#[test]
fn turns_cli_accepts_one_thread_and_never_a_prompt() {
    use crate::cli::{HELP, Parsed, parse};
    let id = ThreadId::random();
    let args = |words: &[&str]| parse(words.iter().map(std::ffi::OsString::from));
    assert_eq!(args(&["turns", &id.to_string()]), Ok(Parsed::Turns(id)));
    assert_eq!(args(&["turns", "--help"]), Ok(Parsed::Help));
    assert!(HELP.contains("sheprd-acp turns THREAD"));
    assert!(args(&["turns", "xyz"]).is_err());
    assert!(args(&["turns", &id.to_string(), "send"]).is_err());
}

#[test]
fn receipts_omit_prompt_text_and_never_block_rewind_after_completion() {
    use crate::session::durable::pending;
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    assert!(!pending(dir.path(), id).unwrap());
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "private first prompt");
    assert!(pending(dir.path(), id).unwrap());
    h.respond(turn, json!({"stopReason":"end_turn"}));
    assert!(!pending(dir.path(), id).unwrap());
    let path = dir.path().join(format!("{id}.turns"));
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("private first prompt")
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
}

#[test]
fn agent_exit_holds_active_and_waiting_without_resubmission() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let first = h.command(1, typed("running"));
    let second = h.command(1, typed("waiting"));
    h.input(Input::AgentExited {
        harness: HarnessId::default(),
        code: Some(1),
        stderr: vec![],
    });
    assert_eq!(
        h.transcript()
            .queued
            .iter()
            .map(|q| q.id)
            .collect::<Vec<_>>(),
        [first, second]
    );
    assert!(h.transcript().queued.iter().all(|q| q.held));
    drop(h);
    let h = kept(dir.path(), id, Some("s1"));
    assert!(h.prompts.borrow().is_empty());
    assert_eq!(h.transcript().queued.len(), 2);
}

#[test]
fn wrong_thread_and_oversized_storage_fail_closed() {
    use crate::session::durable::pending;
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    prompt(&mut h, 1, "one");
    drop(h);
    let other = ThreadId::random();
    let path = dir.path().join(format!("{other}.turns"));
    std::fs::copy(dir.path().join(format!("{id}.turns")), &path).unwrap();
    assert!(pending(dir.path(), other).is_err());
    std::fs::File::create(&path)
        .unwrap()
        .set_len(4 * 1024 * 1024 + 1)
        .unwrap();
    assert!(pending(dir.path(), other).is_err());
}

#[test]
fn missing_native_or_hook_confirmation_cannot_replay_at_turn_end() {
    for hook in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut h = kept(dir.path(), ThreadId::random(), None);
        let turn = prompt(&mut h, 1, "one");
        h.session.can_steer = true;
        if hook {
            h.session.hook_steer.activate();
        }
        let target = h.command(1, typed("steered"));
        h.command(1, Command::SendNow { id: target });
        if hook {
            let lease = h.session.hook_steer.lease_batch(65536).0;
            assert_eq!(lease.ids, [target]);
            h.session.steer_confirm(lease.epoch, lease.ids, false);
            assert!(h.session.hook_steer.lease_batch(65536).0.ids.is_empty());
        }
        h.respond(turn, json!({"stopReason":"end_turn"}));
        assert_eq!(*h.prompts.borrow(), ["one"]);
        assert!(h.transcript().queued[0].held);
    }
}

#[test]
fn transcript_failure_does_not_release_the_journal_lock_or_drop_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    std::fs::create_dir(thread::record_path(dir.path(), &id)).unwrap();
    let turn = prompt(&mut h, 1, "first");
    h.respond(turn, json!({"stopReason":"end_turn"}));
    assert!(h.session.keep.is_none());
    assert!(matches!(
        thread::Lock::acquire(dir.path(), &id),
        Err(thread::Error::Locked)
    ));
    assert!(!crate::session::durable::pending(dir.path(), id).unwrap());
    prompt(&mut h, 1, "second");
    assert!(crate::session::durable::pending(dir.path(), id).unwrap());
}

#[test]
fn retried_budget_off_cannot_undo_a_later_pause() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    let turn = prompt(&mut h, 1, "setup");
    h.respond(turn, json!({"stopReason":"end_turn"}));
    let off = h.command(1, typed("/budget off"));
    h.command(1, typed("/budget pause"));
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    retry(&mut h, off, typed("/budget off"));
    h.command(1, typed("must stay blocked"));
    assert!(h.prompts.borrow().is_empty(), "stale retry unpaused budget");
}

#[test]
fn restart_with_budget_holds_pending_until_explicit_send() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::random();
    let mut h = kept(dir.path(), id, None);
    h.command(1, typed("/budget set turns=2"));
    let first = prompt(&mut h, 1, "once");
    let next = h.command(1, typed("later"));
    h.command(1, typed("/budget pause"));
    h.respond(first, json!({"stopReason":"end_turn"}));
    drop(h);
    let mut h = kept(dir.path(), id, Some("s1"));
    h.command(1, Command::SendNow { id: next });
    assert!(h.prompts.borrow().is_empty());
    h.command(1, typed("/budget resume"));
    h.command(1, Command::SendNow { id: next });
    assert_eq!(*h.prompts.borrow(), ["later"]);
}
