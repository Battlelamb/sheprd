use std::time::{Duration, Instant};

use super::harnesses::{choosing, requests};
use super::threads::{respond_as, start};
use super::*;

fn later(minutes: u64) -> Instant {
    Instant::now() + Duration::from_secs(minutes * 60)
}

fn finished() -> Harness {
    let mut chat = choosing();
    chat.session.configure_idle(30);
    chat.session.can_load_session = true;
    chat.session.config.given = crate::mcp::Given::Launched { reads: true };
    let turn = prompt(&mut chat, 1, "first");
    chat.agent_says("answer");
    chat.respond(turn, json!({"stopReason":"end_turn"}));
    chat
}

fn exit(chat: &mut Harness) -> Flow {
    chat.input(Input::AgentExited {
        harness: HarnessId(0),
        code: None,
        stderr: vec![],
    })
}

fn send(chat: &mut Harness) -> Flow {
    chat.input(Input::Command {
        conn: ConnId(1),
        id: CommandId::random(),
        command: Command::Prompt {
            text: "next".into(),
            attachments: vec![],
            origin: None,
        },
    })
}

#[test]
fn sleeping_preserves_the_pane_and_waits_for_the_old_writer_on_fast_wake() {
    let mut chat = finished();
    let before = chat.transcript().clone();
    assert!(!chat.session.idle_at(later(29), |_, _| panic!()));
    assert!(
        chat.session
            .idle_at(later(31), |agent, id| agent == Agent::Claude && id == "s1")
    );
    assert_eq!(&before, chat.transcript());
    let client = chat.subscribe(1, false, None);
    assert!(matches!(drain(&client)[1], ServerMessage::Snapshot { .. }));
    chat.agent_says("late output");
    assert_eq!(chat.transcript().entries, before.entries);
    assert_eq!(send(&mut chat), Flow::Continue);
    assert_eq!(chat.transcript().status, Status::Starting);
    assert_eq!(chat.transcript().queued.len(), 1);
    assert_eq!(
        exit(&mut chat),
        Flow::Launch {
            agent: Agent::Claude,
            harness: HarnessId(1),
            load: Some("s1".into()),
        }
    );
    let (agent, open) = start(&mut chat, 1, json!({"loadSession": true}));
    assert_eq!(open["method"], "session/load");
    assert_eq!(open["params"]["sessionId"], "s1");
    respond_as(
        &mut chat,
        1,
        open["id"].as_i64().unwrap(),
        json!({
            "sessionId":"s1","modes":{"currentModeId":"plan", "availableModes":[
                {"id":"default","name":"Default"},{"id":"plan","name":"Plan"}]}
        }),
    );
    assert_eq!(chat.transcript().status, Status::Starting);
    let settings = requests(&agent);
    assert_eq!(settings.len(), 1);
    assert_eq!(settings[0]["method"], "session/set_mode");
    assert_eq!(settings[0]["params"]["modeId"], "default");
    respond_as(&mut chat, 1, settings[0]["id"].as_i64().unwrap(), json!({}));
    let sent = requests(&agent);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "session/prompt");
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], "next");
    assert!(chat.transcript().queued.is_empty());
    assert!(chat.handoffs().is_empty());
}

#[test]
fn refused_resume_holds_the_prompt_and_never_opens_a_blank_session() {
    let mut chat = finished();
    assert!(chat.session.idle_at(later(31), |_, _| true));
    assert_eq!(exit(&mut chat), Flow::Continue);
    assert!(matches!(
        send(&mut chat),
        Flow::Launch { load: Some(_), .. }
    ));
    let (agent, open) = start(&mut chat, 1, json!({"loadSession":true}));
    chat.input(Input::Agent(
        HarnessId(1),
        Inbound::Response {
            id: wire::RequestId::Number(open["id"].as_i64().unwrap()),
            result: Err(wire::Error::internal_error()),
        },
    ));
    assert!(requests(&agent).is_empty());
    assert!(matches!(chat.transcript().status, Status::Failed { .. }));
    assert_eq!(chat.transcript().queued[0].text, "next");
    assert!(chat.transcript().queued[0].held);
    assert_eq!(
        chat.input(Input::Command {
            conn: ConnId(1),
            id: CommandId::random(),
            command: Command::Restart
        }),
        Flow::Launch {
            agent: Agent::Claude,
            harness: HarnessId(2),
            load: Some("s1".into())
        }
    );
    assert!(chat.session.config.require_load);
}

#[test]
fn idle_guards_keep_work_drafts_and_unresumable_agents() {
    let mut chat = finished();
    assert!(!chat.session.idle_at(later(31), |_, _| false));
    chat.session.configure_idle(0);
    assert!(!chat.session.idle_at(later(90), |_, _| true));
    for case in 0..10 {
        let mut chat = finished();
        match case {
            0 => {
                prompt(&mut chat, 1, "busy");
            }
            1 => chat.session.transcript.draft.as_mut().unwrap().text = "typing".into(),
            2 => chat.session.can_load_session = false,
            3 => chat.session.config.exit_with_agent = true,
            4 => chat.session.config.given = crate::mcp::Given::Not,
            5 => chat.session.config.harness = Some(Agent::Antigravity),
            6 => chat.update(json!({
                "sessionUpdate":"tool_call","toolCallId":"server","title":"server",
                "kind":"execute","status":"completed",
                "_meta":{"herdr":{"activity":{"kind":"shell","state":"running"}}}
            })),
            7 => {
                ask_permission(&mut chat, 7);
            }
            8 => {
                chat.session.set_mode("plan".into()).unwrap();
            }
            _ => {
                let id = prompt(&mut chat, 1, "work");
                send(&mut chat);
                chat.session.hold_queue();
                chat.respond(id, json!({"stopReason":"end_turn"}));
                assert_eq!(chat.transcript().queued.len(), 1);
            }
        }
        assert!(!chat.session.idle_at(later(31), |_, _| true), "case {case}");
    }
}

#[test]
fn idle_trimming_preserves_reconnect_and_limits_the_log_to_replayable_changes() {
    let mut chat = finished();
    let cursor = chat.session.cursor();
    for _ in 0..=CATCH_UP {
        chat.session.notice(NoticeLevel::Info, "note".into());
    }
    assert_eq!(chat.session.log.len(), CATCH_UP as usize);
    let last = chat.session.cursor();
    chat.session.notice(NoticeLevel::Info, "last".into());
    assert!(!chat.session.idle_at(later(6), |_, _| panic!()));
    assert!(chat.session.log.is_empty());
    assert_eq!(chat.session.log_bytes, 0);
    let legacy = chat.subscribe(1, true, Some(cursor));
    assert!(matches!(drain(&legacy)[1], ServerMessage::Snapshot { .. }));
    let delta = chat.subscribe_with_delta(2, true, Some(last), true);
    let messages = drain(&delta);
    let ServerMessage::DeltaSnapshot(delta) = &messages[1] else {
        panic!("delta")
    };
    assert_eq!(delta.entries.len(), 1);
    assert_eq!(delta.entries[0].kind.text(), Some("last"));
}

#[test]
fn a_lost_permission_mode_holds_the_prompt_after_wake() {
    let mut chat = finished();
    assert!(chat.session.idle_at(later(31), |_, _| true));
    exit(&mut chat);
    send(&mut chat);
    let (agent, open) = start(&mut chat, 1, json!({"loadSession":true}));
    respond_as(
        &mut chat,
        1,
        open["id"].as_i64().unwrap(),
        json!({"sessionId":"s1"}),
    );
    assert!(requests(&agent).is_empty());
    assert_eq!(chat.transcript().status, Status::Idle);
    assert!(chat.transcript().queued[0].held);
}

#[test]
fn changing_a_setting_wakes_the_agent_without_a_prompt() {
    let mut chat = finished();
    assert!(chat.session.idle_at(later(31), |_, _| true));
    exit(&mut chat);
    let flow = chat.input(Input::Command {
        conn: ConnId(1),
        id: CommandId::random(),
        command: Command::SetMode { id: "plan".into() },
    });
    assert!(matches!(flow, Flow::Launch { load: Some(_), .. }));
    let (agent, open) = start(&mut chat, 1, json!({"loadSession":true}));
    respond_as(
        &mut chat,
        1,
        open["id"].as_i64().unwrap(),
        json!({
            "sessionId":"s1","modes":{"currentModeId":"default", "availableModes":[
                {"id":"default","name":"Default"},{"id":"plan","name":"Plan"}]}
        }),
    );
    let sent = requests(&agent);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["modeId"], "plan");
}

#[test]
fn a_different_session_never_receives_a_sleeping_chats_prompt() {
    let mut chat = finished();
    assert!(chat.session.idle_at(later(31), |_, _| true));
    exit(&mut chat);
    send(&mut chat);
    let (agent, open) = start(&mut chat, 1, json!({"loadSession": true}));
    respond_as(
        &mut chat,
        1,
        open["id"].as_i64().unwrap(),
        json!({"sessionId":"other"}),
    );
    assert!(requests(&agent).is_empty());
    assert!(matches!(chat.transcript().status, Status::Failed { .. }));
    assert!(chat.transcript().queued[0].held);
}
