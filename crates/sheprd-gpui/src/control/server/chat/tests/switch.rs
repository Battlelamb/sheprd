use super::super::switch::{poll_ack, submit};
use super::*;
use sheprd_chat_protocol::{
    Agent, Choice, ConfigOption, Cursor, EndpointId, Harnesses, OptionCategory, OptionKind,
    Rejection, ServerMessage, Status, Transcript, VERSION,
};
use std::time::Instant;

fn switch_op(agent: Option<&str>, model: Option<&str>, pane: Option<&str>) -> ChatOp {
    ChatOp::Switch {
        agent: agent.map(str::to_owned),
        model: model.map(str::to_owned),
        pane: pane.map(str::to_owned),
    }
}

fn gemini_transcript() -> Transcript {
    let mut transcript = Transcript::new("Gemini");
    transcript.status = Status::Idle;
    transcript.harnesses = Some(Harnesses {
        available: vec![Agent::Claude, Agent::Gemini],
        current: Some(Agent::Gemini),
    });
    transcript.options = vec![ConfigOption {
        category: OptionCategory::Model,
        description: None,
        id: "model".into(),
        kind: OptionKind::Select {
            choices: vec![
                Choice {
                    description: None,
                    group: None,
                    id: "gemini-2.5-pro".into(),
                    name: "Gemini 2.5 Pro".into(),
                },
                Choice {
                    description: None,
                    group: None,
                    id: "gemini-2.5-flash".into(),
                    name: "Gemini 2.5 Flash".into(),
                },
            ],
            current: "gemini-2.5-pro".into(),
        },
        name: "Model".into(),
    }];
    transcript
}

pub(super) fn attach_gemini_pane(
    view: &gpui::Entity<crate::SheprdWindow>,
    cx: &mut gpui::VisualTestContext,
) {
    view.update(cx, |view, _| {
        let target = crate::chat::Target {
            endpoint: EndpointId::random(),
            existing: None,
            pane_id: "p1".into(),
            route: crate::chat::Route::Local,
            surface: crate::chat::Surface::Herdr,
        };
        view.chats
            .reconcile(vec![target], Instant::now(), &mut |_, _, _| {
                Err(crate::chat::Error::Start(
                    crate::chat::StartError::ProgramUnknown,
                ))
            });
        let pane = view.chats.pane_mut("p1").unwrap();
        pane.session
            .receive(ServerMessage::Welcome {
                agent: "Gemini".into(),
                pane: Some("p1".into()),
                version: VERSION,
            })
            .unwrap();
        pane.session
            .receive(ServerMessage::Snapshot {
                cursor: Cursor::new_epoch(),
                transcript: Box::new(gemini_transcript()),
            })
            .unwrap();
    });
}

#[gpui::test]
fn chat_switch_validates_agent_model_and_target_pane(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        assert_eq!(
            code(&serve(call(switch_op(None, None, Some("w1:p1"))), cx)),
            Some(ErrorCode::NoWindow)
        );
        assert_eq!(
            code(&serve(
                call(switch_op(Some("claude"), None, Some("w1:p1"))),
                cx
            )),
            Some(ErrorCode::Failed)
        );
    });

    let (view, cx) = cx.add_window_view(fixture_window);
    cx.cx.update(|cx| {
        assert_eq!(
            submit(
                &Caller::default(),
                Some("unknown".into()),
                None,
                Some("w1:p1".into()),
                cx,
            )
            .err()
            .as_ref()
            .and_then(code),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(
            submit(
                &Caller::default(),
                None,
                Some("   ".into()),
                Some("w1:p1".into()),
                cx,
            )
            .err()
            .as_ref()
            .and_then(code),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(
            submit(
                &Caller::default(),
                Some("claude".into()),
                None,
                Some("w1:p1".into()),
                cx,
            )
            .err()
            .as_ref()
            .and_then(code),
            Some(ErrorCode::NotFound)
        );
    });
    view.update(cx, |view, _| view.live.snapshot = None);
    cx.cx.update(|cx| {
        assert_eq!(
            code(&serve(call(switch_op(None, None, None)), cx)),
            Some(ErrorCode::InvalidRequest)
        );
    });
}

#[gpui::test]
fn rejected_switch_returns_error_and_does_not_update_last_started(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    attach_gemini_pane(&view, cx);

    let Ok(submitted) = cx.cx.update(|cx| {
        submit(
            &Caller::default(),
            Some("claude".into()),
            None,
            Some("p1".into()),
            cx,
        )
    }) else {
        panic!("switch should submit");
    };

    // Before the chat acknowledges, no response is ready and last_started is unchanged.
    assert_eq!(cx.cx.update(|cx| poll_ack(&submitted, cx)), None);
    assert_eq!(view.read_with(cx, |view, _| view.chats.last_started), None);

    // The chat rejects the switch (e.g. while replaying an initial --load).
    view.update(cx, |view, _| {
        view.chats
            .pane_mut("p1")
            .unwrap()
            .session
            .receive(ServerMessage::Ack {
                id: submitted.command_id,
                rejected: Some(Rejection::AgentFixed),
            })
            .unwrap();
    });
    let Some(response) = cx.cx.update(|cx| poll_ack(&submitted, cx)) else {
        panic!("rejected Ack should produce a response");
    };
    assert_eq!(code(&response), Some(ErrorCode::Unsupported));
    assert_eq!(view.read_with(cx, |view, _| view.chats.last_started), None);
}

#[gpui::test]
fn accepted_switch_and_model_rejection_report_after_ack(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    attach_gemini_pane(&view, cx);

    // Model-only switch: rejected Ack surfaces as an error.
    let Ok(submitted_model) = cx.cx.update(|cx| {
        submit(
            &Caller::default(),
            None,
            Some("Gemini 2.5 Flash".into()),
            Some("p1".into()),
            cx,
        )
    }) else {
        panic!("model switch should submit");
    };
    assert_eq!(cx.cx.update(|cx| poll_ack(&submitted_model, cx)), None);
    view.update(cx, |view, _| {
        view.chats
            .pane_mut("p1")
            .unwrap()
            .session
            .receive(ServerMessage::Ack {
                id: submitted_model.command_id,
                rejected: Some(Rejection::UnknownSetting),
            })
            .unwrap();
    });
    let Some(response) = cx.cx.update(|cx| poll_ack(&submitted_model, cx)) else {
        panic!("rejected model Ack should produce a response");
    };
    assert_eq!(code(&response), Some(ErrorCode::InvalidRequest));

    // Same-agent switch: rejected Ack surfaces as an error.
    let Ok(submitted_same) = cx.cx.update(|cx| {
        submit(
            &Caller::default(),
            Some("gemini".into()),
            None,
            Some("p1".into()),
            cx,
        )
    }) else {
        panic!("same-agent switch should submit");
    };
    view.update(cx, |view, _| {
        view.chats
            .pane_mut("p1")
            .unwrap()
            .session
            .receive(ServerMessage::Ack {
                id: submitted_same.command_id,
                rejected: Some(Rejection::AgentFixed),
            })
            .unwrap();
    });
    let Some(response) = cx.cx.update(|cx| poll_ack(&submitted_same, cx)) else {
        panic!("rejected same-agent Ack should produce a response");
    };
    assert_eq!(code(&response), Some(ErrorCode::Unsupported));

    // Agent switch: accepted Ack after a new-epoch Snapshot reports switched
    // immediately (scheduled: false) and updates last_started.
    let Ok(submitted_agent) = cx.cx.update(|cx| {
        submit(
            &Caller::default(),
            Some("claude".into()),
            Some("opus".into()),
            Some("p1".into()),
            cx,
        )
    }) else {
        panic!("agent switch should submit");
    };
    view.update(cx, |view, _| {
        let mut claude = Transcript::new("Claude");
        claude.harnesses = Some(Harnesses {
            available: vec![Agent::Claude, Agent::Gemini],
            current: Some(Agent::Claude),
        });
        let pane = view.chats.pane_mut("p1").unwrap();
        pane.session
            .receive(ServerMessage::Snapshot {
                cursor: Cursor::new_epoch(),
                transcript: Box::new(claude),
            })
            .unwrap();
        pane.session
            .receive(ServerMessage::Ack {
                id: submitted_agent.command_id,
                rejected: None,
            })
            .unwrap();
    });
    let Some(response) = cx.cx.update(|cx| poll_ack(&submitted_agent, cx)) else {
        panic!("accepted Ack should produce a response");
    };
    assert_eq!(
        response,
        Response::Chat {
            reply: Reply::Switched {
                pane_id: "p1".into(),
                agent: "claude".into(),
                model: Some("opus".into()),
                scheduled: false,
            }
        }
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.chats.last_started),
        Some(Agent::Claude)
    );
}
