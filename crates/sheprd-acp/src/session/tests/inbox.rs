use super::*;
use sheprd_chat_protocol::inbox::{Action, Edit};

mod failover;

fn edit(h: &Harness, action: Action) -> Edit {
    let s = h.transcript().inbox.unwrap();
    Edit {
        action,
        session: s.session,
        revision: s.revision,
        until_ms: Some(now_ms() + 120_000),
    }
}

#[test]
fn inbox_undo_is_conditional_and_does_not_replay() {
    let mut h = ready();
    let settle = edit(&h, Action::Settle);
    h.session.edit_inbox(settle).unwrap();
    assert!(h.transcript().inbox.unwrap().settled);
    assert!(h.session.edit_inbox(settle).is_err());
    let undo = edit(&h, Action::Undo);
    h.session.edit_inbox(undo).unwrap();
    assert!(!h.transcript().inbox.unwrap().deferred());
    assert!(h.session.edit_inbox(undo).is_err());
    let mut replaced = ready();
    assert!(replaced.session.edit_inbox(settle).is_err());
}

#[test]
fn inbox_new_input_and_questions_wake_and_prevent_settling() {
    let mut h = ready();
    let snooze = edit(&h, Action::Snooze);
    h.session.edit_inbox(snooze).unwrap();
    prompt(&mut h, 0, "task");
    assert!(!h.transcript().inbox.unwrap().deferred());
    let settle = edit(&h, Action::Settle);
    assert!(h.session.edit_inbox(settle).is_err());
    let snooze = edit(&h, Action::Snooze);
    h.session.edit_inbox(snooze).unwrap();
    ask_permission(&mut h, 42);
    assert!(!h.transcript().inbox.unwrap().deferred());
    let snooze = edit(&h, Action::Snooze);
    assert!(h.session.edit_inbox(snooze).is_err());
}

#[test]
fn inbox_unknown_and_changed_deadlines_fail_closed() {
    let mut h = ready();
    h.session.quota(None, true);
    let resume = edit(&h, Action::Resume);
    assert!(h.session.edit_inbox(resume).is_err());
    let at = now_ms() + 60_000;
    h.session.quota(Some(at), false);
    let snooze = Edit {
        until_ms: Some(at),
        ..edit(&h, Action::UntilReset)
    };
    h.session.edit_inbox(snooze).unwrap();
    h.session.quota(Some(at + 10_000), false);
    let s = h.transcript().inbox.unwrap();
    assert!(s.changed && !s.scheduled && !s.deferred());
    assert!(h.session.edit_inbox(snooze).is_err());
}

fn scheduled() -> (Harness, tempfile::TempDir, u64, Edit) {
    let mut h = ready();
    let dir = tempfile::tempdir().unwrap();
    let now = now_ms();
    let at = now + 60_000;
    h.session.quota(Some(at), true);
    sheprd_chat_protocol::inbox::release(dir.path(), now, 1).unwrap();
    let arm = Edit {
        until_ms: Some(at),
        ..edit(&h, Action::Resume)
    };
    h.session
        .edit_inbox_at(arm, now, || Some(dir.path().to_owned()))
        .unwrap();
    assert!(h.transcript().inbox.unwrap().scheduled);
    assert!(h.session.edit_inbox(arm).is_err());
    (h, dir, at, arm)
}

#[test]
fn inbox_daemon_release_continues_once_and_never_rearms_a_limit_loop() {
    let (mut h, dir, at, _) = scheduled();
    h.session.poll_recovery_at(at);
    assert!(h.sent().is_empty());
    assert_eq!(
        sheprd_chat_protocol::inbox::release(dir.path(), at, 1)
            .unwrap()
            .granted,
        1
    );
    h.session.poll_recovery_at(at);
    h.session.poll_recovery_at(at + 1);
    let messages = h.sent();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["method"], "session/prompt");
    assert!(h.transcript().queued.is_empty());
    assert_eq!(
        sheprd_chat_protocol::inbox::release(dir.path(), at + 2, 1)
            .unwrap()
            .held,
        1
    );
    h.respond(
        messages[0]["id"].as_i64().unwrap(),
        json!({"stopReason":"end_turn"}),
    );
    assert_eq!(
        sheprd_chat_protocol::inbox::release(dir.path(), at + 3, 1)
            .unwrap()
            .held,
        0
    );
    let next = at + 60_000;
    h.session.quota(Some(next), true);
    assert!(h.transcript().inbox.unwrap().attempted);
    let again = Edit {
        until_ms: Some(next),
        ..edit(&h, Action::Resume)
    };
    assert!(
        h.session
            .edit_inbox_at(again, at, || Some(dir.path().to_owned()))
            .is_err()
    );
}

#[test]
fn inbox_even_released_tickets_fail_closed_on_cancellation_change_or_expiry() {
    for case in 0..4 {
        let (mut h, dir, at, _) = scheduled();
        assert_eq!(
            sheprd_chat_protocol::inbox::release(dir.path(), at, 1)
                .unwrap()
                .granted,
            1
        );
        match case {
            0 => {
                let cancel = edit(&h, Action::Cancel);
                h.session.edit_inbox(cancel).unwrap();
            }
            1 => h.session.quota(Some(at + 2000), false),
            2 => {
                prompt(&mut h, 0, "something else");
            }
            _ => h
                .session
                .poll_recovery_at(at + sheprd_chat_protocol::inbox::GRACE_MS + 1),
        }
        h.session.poll_recovery_at(at + 1);
        assert!(!h.transcript().inbox.unwrap().scheduled);
        assert!(h.sent().is_empty());
    }
}

#[test]
fn inbox_rejects_stale_selection_and_restores_reset_dependency_on_undo() {
    let mut h = ready();
    let stale = edit(&h, Action::Snooze);
    prompt(&mut h, 0, "new input");
    assert!(h.session.edit_inbox(stale).is_err());
    let mut h = ready();
    let at = now_ms() + 60_000;
    h.session.quota(Some(at), true);
    for action in [Action::UntilReset, Action::Wake, Action::Undo] {
        let command = Edit {
            until_ms: Some(at),
            ..edit(&h, action)
        };
        h.session.edit_inbox(command).unwrap();
    }
    assert!(h.transcript().inbox.unwrap().deferred());
    h.session.quota(None, false);
    assert!(!h.transcript().inbox.unwrap().deferred());
}

#[test]
fn inbox_draft_cancels_even_if_cleared_before_reset() {
    let (mut h, dir, at, _) = scheduled();
    let editor = sheprd_chat_protocol::EditorId::random();
    for text in ["new plan", ""] {
        h.command(
            1,
            Command::SetDraft {
                editor,
                text: text.to_owned(),
            },
        );
    }
    assert!(!h.transcript().inbox.unwrap().scheduled);
    assert_eq!(
        sheprd_chat_protocol::inbox::release(dir.path(), at, 1)
            .unwrap()
            .granted,
        0
    );
    h.session.poll_recovery_at(at);
    assert!(h.sent().is_empty());
}

#[test]
fn inbox_deadline_and_errors_wake_and_progress_does_not() {
    let mut h = ready();
    let snooze = edit(&h, Action::Snooze);
    h.session.edit_inbox(snooze).unwrap();
    h.session.poll_recovery_at(snooze.until_ms.unwrap() - 1);
    assert!(h.transcript().inbox.unwrap().deferred());
    h.session.poll_recovery_at(snooze.until_ms.unwrap());
    assert!(!h.transcript().inbox.unwrap().deferred());
    let snooze = edit(&h, Action::Snooze);
    h.session.edit_inbox(snooze).unwrap();
    h.session.emit(Change::Clients { count: 2 });
    assert!(h.transcript().inbox.unwrap().deferred());
    let error = h
        .session
        .projector
        .notice(NoticeLevel::Error, "Task failed".to_owned());
    h.session.emit(error);
    assert!(!h.transcript().inbox.unwrap().deferred());
}

#[test]
fn inbox_settings_requests_withdraw_consent_before_the_agent_answers() {
    for (method, pending) in [
        ("session/set_mode", Pending::SetMode("plan".into())),
        ("session/set_model", Pending::SetModel("other".into())),
        ("session/set_config_option", Pending::SetOption),
    ] {
        let (mut h, dir, at, _) = scheduled();
        sheprd_chat_protocol::inbox::release(dir.path(), at, 1).unwrap();
        assert!(h.session.request(method, &json!({}), pending));
        let request = h.last_request(method);
        assert!(!h.transcript().inbox.unwrap().scheduled);
        let rearm = Edit {
            until_ms: Some(at),
            ..edit(&h, Action::Resume)
        };
        assert!(
            h.session
                .edit_inbox_at(rearm, at - 1, || Some(dir.path().to_owned()))
                .is_err()
        );
        let now = Edit {
            action: Action::ResumeNow,
            ..rearm
        };
        assert!(h.session.edit_inbox_at(now, at, || None).is_err());
        h.session.poll_recovery_at(at);
        assert!(h.sent().is_empty());
        h.respond(request["id"].as_i64().unwrap(), json!({}));
        h.session.poll_recovery_at(at + 1);
        assert!(h.sent().is_empty());
    }
}

#[test]
fn inbox_rejected_setting_does_not_cancel_a_valid_confirmation() {
    let (mut h, _dir, _at, _) = scheduled();
    assert!(h.session.set_mode("nonexistent".into()).is_err());
    assert!(h.transcript().inbox.unwrap().scheduled);
    h.session.set_mode("plan".into()).unwrap();
    assert!(!h.transcript().inbox.unwrap().scheduled);
}

#[test]
fn push_mute_survives_activity_and_requires_explicit_reversal() {
    let mut h = ready();
    let mute = edit(&h, Action::MutePush);
    h.session.edit_inbox(mute).unwrap();
    assert!(h.session.edit_inbox(mute).is_err());
    assert_eq!(ready().transcript().inbox.unwrap().push_enabled, Some(true));
    prompt(&mut h, 0, "task");
    ask_permission(&mut h, 42);
    assert_eq!(h.transcript().inbox.unwrap().push_enabled, Some(false));
    let enable = edit(&h, Action::UnmutePush);
    h.session.edit_inbox(enable).unwrap();
    assert_eq!(h.transcript().inbox.unwrap().push_enabled, Some(true));
    let undo = edit(&h, Action::Undo);
    assert!(h.session.edit_inbox(undo).is_err());
    assert_eq!(h.transcript().inbox.unwrap().push_enabled, Some(true));
    let again = edit(&h, Action::MutePush);
    h.session.edit_inbox(again).unwrap();
    assert_eq!(h.transcript().inbox.unwrap().push_enabled, Some(false));
}

#[test]
fn push_mute_is_set_before_the_first_prompt() {
    let mut h = ready();
    h.session.link_delegation("task", true);
    prompt(&mut h, 0, "task");
    assert_eq!(h.transcript().inbox.unwrap().push_enabled, Some(false));
}
