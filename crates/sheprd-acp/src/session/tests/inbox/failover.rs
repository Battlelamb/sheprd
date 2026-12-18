use super::*;
use crate::session::tests::{harnesses, threads};

fn codex() -> Harness {
    codex_with_thread(None)
}

fn codex_with_thread(thread: Option<ThreadStart>) -> Harness {
    let mut h = harness_with(Config {
        thread,
        agent: "Codex".into(),
        harness: Some(Agent::Codex),
        choices: Some(vec![Agent::Codex, Agent::Claude]),
        ..config()
    });
    h.session.start();
    let init = h.last_request("initialize")["id"].as_i64().unwrap();
    h.respond(init, json!({"protocolVersion":1,"agentCapabilities":{}}));
    let new = h.last_request("session/new")["id"].as_i64().unwrap();
    h.respond(new, json!({"sessionId":"s1"}));
    h
}

fn quota() -> wire::Error {
    let mut error = crate::harness::out::failure("quota");
    error.data = Some(json!({
        "sheprd_codex_limit":true, "matched_turn":true, "reset_ms":now_ms()+120_000
    }));
    error
}

fn limited() -> Harness {
    let mut h = codex();
    let turn = prompt(&mut h, 1, "original task");
    h.agent_says("partial progress");
    h.fail(turn, quota());
    h
}

fn request(h: &Harness, agent: Agent) -> Edit {
    Edit {
        until_ms: None,
        ..edit(h, Action::RequestFailover(agent))
    }
}

fn offer(h: &mut Harness) -> (PermissionId, String) {
    let edit = request(h, Agent::Claude);
    let encoded = serde_json::to_value(edit).unwrap();
    assert_eq!(encoded["action"], json!({"request_failover":"claude"}));
    let client = h.subscribe(1, false, None);
    let id = h.command(
        1,
        Command::Inbox {
            edit: serde_json::from_value(encoded).unwrap(),
        },
    );
    assert_eq!(harnesses::rejection(&drain(&client), id), None);
    assert_eq!(h.session.edit_inbox(edit), Err(Rejection::NotReady));
    assert!(h.switched.borrow().is_empty());
    let permission = &h.transcript().permissions[0];
    assert!(permission.title.contains("Claude"));
    assert!(permission.title.contains("chat context"));
    assert!(permission.allow_option().is_none());
    (permission.id, permission.options[1].id.clone())
}

#[test]
fn only_a_bound_confirmation_switches_and_the_next_prompt_carries_context() {
    let mut h = limited();
    let (permission, option) = offer(&mut h);
    let answer = |option| Input::Command {
        conn: ConnId(1),
        id: CommandId::random(),
        command: Command::Answer { permission, option },
    };
    let mut other = limited();
    let (_, unrelated) = offer(&mut other);
    assert_eq!(h.input(answer(unrelated)), Flow::Continue);
    assert!(h.transcript().is_blocked());
    assert_eq!(
        h.input(answer(option.clone())),
        Flow::Launch {
            agent: Agent::Claude,
            harness: HarnessId(1),
            load: None
        }
    );
    assert_eq!(h.input(answer(option)), Flow::Continue);
    assert_eq!(*h.switched.borrow(), [Agent::Claude]);
    assert!(!h.transcript().is_blocked());
    let (outbox, open) = threads::start(&mut h, 1, json!({}));
    threads::respond_as(
        &mut h,
        1,
        open["id"].as_i64().unwrap(),
        json!({"sessionId":"c1"}),
    );
    assert!(harnesses::requests(&outbox).is_empty());
    assert!(h.transcript().queued.is_empty());
    let (_, blocks) = threads::sent_prompt(&mut h, &outbox, "review the work");
    assert!(
        blocks
            .iter()
            .any(|text| text.contains("| User: original task"))
    );
    assert!(blocks.iter().any(|text| text.contains("partial progress")));
    assert!(blocks.iter().any(|text| text.contains("review the work")));
}

#[test]
fn decline_spends_only_the_switch_and_preserves_resume_at_reset() {
    let mut h = limited();
    let (permission, _) = offer(&mut h);
    let stay = h.transcript().permissions[0].options[0].id.clone();
    h.command(
        1,
        Command::Answer {
            permission,
            option: stay,
        },
    );
    assert!(!h.transcript().is_blocked());
    assert!(h.session.edit_inbox(request(&h, Agent::Claude)).is_err());
    let at = h.transcript().inbox.unwrap().reset_ms;
    let arm = Edit {
        until_ms: at,
        ..edit(&h, Action::Resume)
    };
    let dir = tempfile::tempdir().unwrap();
    let now = now_ms();
    sheprd_chat_protocol::inbox::release(dir.path(), now, 1).unwrap();
    h.session
        .edit_inbox_at(arm, now, || Some(dir.path().into()))
        .unwrap();
    assert!(h.transcript().inbox.unwrap().scheduled);
    assert!(h.switched.borrow().is_empty());
}

#[test]
fn stale_answers_never_override_new_input_settings_or_deadlines() {
    for case in 0..4 {
        let mut h = limited();
        let (permission, option) = offer(&mut h);
        match case {
            0 => h.session.quota(None, false),
            1 => h.session.set_auto_accept(true),
            2 => {
                h.command(
                    1,
                    Command::SetDraft {
                        editor: sheprd_chat_protocol::EditorId::random(),
                        text: "new plan".into(),
                    },
                );
            }
            _ => h.session.inbox_settings_requested(),
        }
        assert!(!h.transcript().is_blocked());
        h.command(1, Command::Answer { permission, option });
        assert!(h.switched.borrow().is_empty());
    }
}

#[test]
fn failover_requires_typed_current_quota_and_a_quiet_session() {
    for case in 0..7 {
        let mut h = codex();
        let turn = prompt(&mut h, 1, "task");
        let mut error = quota();
        match case {
            0 => error.data = None,
            1 => error.data = Some(json!({"sheprd_codex_limit":true})),
            2 => error.code = wire::Error::auth_required().code,
            3 => {
                ask_permission(&mut h, 42);
            }
            4 => h.session.stop_turn().unwrap(),
            5 => h.session.set_auto_accept(true),
            _ => {
                h.command(
                    1,
                    Command::Prompt {
                        text: "waiting".into(),
                        attachments: vec![],
                        origin: None,
                    },
                );
            }
        }
        h.fail(turn, error);
        assert!(
            h.session.edit_inbox(request(&h, Agent::Claude)).is_err(),
            "{case}"
        );
        assert!(h.switched.borrow().is_empty());
    }
    let mut h = limited();
    assert!(h.session.edit_inbox(request(&h, Agent::Codex)).is_err());
    assert_eq!(
        h.session.edit_inbox(request(&h, Agent::Gemini)),
        Err(Rejection::AgentMissing)
    );
}

#[test]
fn reset_ticket_excludes_failover_and_a_second_limit_does_not_chain() {
    let mut h = limited();
    let at = h.transcript().inbox.unwrap().reset_ms.unwrap();
    let arm = Edit {
        until_ms: Some(at),
        ..edit(&h, Action::Resume)
    };
    let dir = tempfile::tempdir().unwrap();
    let now = now_ms();
    sheprd_chat_protocol::inbox::release(dir.path(), now, 1).unwrap();
    h.session
        .edit_inbox_at(arm, now, || Some(dir.path().into()))
        .unwrap();
    assert!(h.session.edit_inbox(request(&h, Agent::Claude)).is_err());
    assert!(h.transcript().inbox.unwrap().scheduled);
    sheprd_chat_protocol::inbox::release(dir.path(), at, 1).unwrap();
    h.session.poll_recovery_at(at);
    let turn = h.last_request("session/prompt")["id"].as_i64().unwrap();
    h.fail(turn, quota());
    assert!(h.transcript().inbox.unwrap().attempted);
    assert!(h.session.edit_inbox(request(&h, Agent::Claude)).is_err());
}

#[test]
fn unknown_reset_allows_a_switch_but_a_launch_failure_cannot_retry_it() {
    let mut h = limited();
    h.session.quota(None, false);
    let (permission, option) = offer(&mut h);
    h.command(
        1,
        Command::Answer {
            permission,
            option: option.clone(),
        },
    );
    h.session.launch_failed(&crate::Error::AgentSpawn {
        program: "claude".into(),
        source: std::io::ErrorKind::NotFound.into(),
    });
    h.command(1, Command::Answer { permission, option });
    assert_eq!(*h.switched.borrow(), [Agent::Claude]);
    assert!(matches!(h.transcript().status, Status::Failed { .. }));
    assert!(h.transcript().queued.is_empty());
    assert!(h.sent().is_empty());
}

#[test]
fn quota_holds_followups_in_order_and_preserves_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let id = sheprd_chat_protocol::thread::ThreadId::random();
    let mut h = codex_with_thread(Some(ThreadStart::read(dir.path().to_owned(), id).unwrap()));
    let turn = prompt(&mut h, 1, "implement");
    for text in ["test", "publish"] {
        h.command(
            1,
            Command::Prompt {
                text: text.into(),
                origin: None,
                attachments: vec![],
            },
        );
    }
    h.fail(turn, quota());
    assert_eq!(*h.prompts.borrow(), ["implement"]);
    assert!(h.transcript().inbox.unwrap().limited);
    let queue = &h.transcript().queued;
    assert_eq!(
        queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
        ["test", "publish"]
    );
    assert!(queue.iter().all(|q| q.held));
    let next = queue[0].id;
    h.command(1, Command::SendNow { id: next });
    assert_eq!(*h.prompts.borrow(), ["implement", "test"]);
    assert!(h.transcript().queued[0].held);
}
