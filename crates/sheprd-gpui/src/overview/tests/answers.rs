//! Answering a waiting chat from its row, the peek drawer, and the keys.

use super::page::{bounds, click, draw, fixture, row, window};
use crate::{
    SheprdWindow,
    browser::TabId,
    chat::{Error as ChatError, Route, Surface, Target},
    core_terminals::panes::Panes,
    overview::{Open, State},
    sidebar::ActivityPanel,
};
use gpui::{Entity, VisualTestContext};
use sheprd_backend::{AgentStatus, Process, RunState, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{
    ClientMessage, Command, Cursor, EndpointId, Guest, GuestPrompt, Permission, PermissionId,
    PermissionKind, PermissionOption, Question, QuestionOption, ServerMessage, Transcript,
};
use std::time::Instant;

const PANE: &str = "p0";

fn permission(id: u64) -> Permission {
    let option = |id: &str, kind, name: &str| PermissionOption {
        id: id.into(),
        kind,
        name: name.into(),
    };
    Permission {
        call_id: None,
        id: PermissionId(id),
        options: vec![
            option("once", PermissionKind::AllowOnce, "Allow once"),
            option("always", PermissionKind::AllowAlways, "Always allow"),
            option("no", PermissionKind::RejectOnce, "Deny"),
        ],
        question: None,
        guest: None,
        title: "Push to origin?".into(),
    }
}

fn question(multiple: bool) -> Permission {
    Permission {
        options: Vec::new(),
        question: Some(Question {
            file_token: None,
            header: None,
            multiple,
            options: ["Redis", "Postgres", "Memory"]
                .map(|label| QuestionOption {
                    description: None,
                    label: label.into(),
                })
                .into(),
            text: "Where should the counters live?".into(),
        }),
        ..permission(7)
    }
}

fn attach(view: &mut SheprdWindow, pane: &str, surface: Surface, asked: Vec<Permission>) {
    let target = Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface,
    };
    let mut refuse =
        |_: &Target, _: Option<Cursor>, _: Vec<ClientMessage>| Err(ChatError::Handshake);
    view.chats.reconcile_within(
        vec![target.clone()],
        std::slice::from_ref(&target),
        Instant::now(),
        &mut refuse,
    );
    let session = &mut view.chats.pane_mut(pane).unwrap().session;
    session.begin();
    session
        .receive(ServerMessage::Welcome {
            agent: "claude".into(),
            pane: Some(pane.into()),
            version: sheprd_chat_protocol::VERSION,
        })
        .unwrap();
    ask(view, pane, Cursor::new_epoch(), asked);
}

/// What the chat over `pane` waits on from now on.
fn ask(view: &mut SheprdWindow, pane: &str, cursor: Cursor, permissions: Vec<Permission>) {
    let transcript = Transcript {
        agent: "claude".into(),
        permissions,
        ..Transcript::default()
    };
    view.chats
        .pane_mut(pane)
        .unwrap()
        .session
        .receive(ServerMessage::Snapshot {
            cursor,
            transcript: Box::new(transcript),
        })
        .unwrap();
}

fn sent(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext, pane: &str) -> Vec<Command> {
    view.update(cx, |view, _| {
        view.chats
            .pane_mut(pane)
            .unwrap()
            .session
            .resend()
            .into_iter()
            .filter_map(|message| match message {
                ClientMessage::Command { command, .. } => Some(command),
                _ => None,
            })
            .collect()
    })
}

fn tick(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| view.poll_overview(cx));
    draw(cx);
}

/// The page with its blocked agent a chat waiting on `asked`.
fn waiting(
    cx: &mut gpui::TestAppContext,
    asked: Permission,
) -> (Entity<SheprdWindow>, &mut VisualTestContext, String) {
    let (view, cx) = fixture(cx);
    view.update(cx, |view, _| {
        attach(view, PANE, Surface::Herdr, vec![asked])
    });
    tick(&view, cx);
    let blocked = view.update(cx, |view, cx| {
        let rows = view.overview_rows(cx);
        let row = rows.iter().find(|row| row.state == State::Blocked).unwrap();
        row.pick().selector()
    });
    (view, cx, blocked)
}

#[gpui::test]
fn a_click_sends_the_answer_once_and_says_so(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, permission(4));
    // Every answer the agent offers, not the first two.
    assert!(bounds(cx, format!("overview-answer-row-2-{pick}")).is_some());
    click(cx, format!("overview-answer-row-1-{pick}"));
    let expected = [Command::Answer {
        option: "always".into(),
        permission: PermissionId(4),
    }];
    assert_eq!(sent(&view, cx, PANE), expected);
    assert!(bounds(cx, format!("overview-answer-sent-row-{pick}")).is_some());
    assert!(bounds(cx, format!("overview-answer-row-0-{pick}")).is_none());
    // The click answered; it neither opened nor inspected the row.
    assert!(cx.debug_bounds("overview-inspector").is_none());
    assert!(cx.debug_bounds("overview").is_some());
}

#[gpui::test]
fn j_finds_the_waiting_agent_and_a_number_answers_it(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, question(false));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.focus_activity_section(window, cx));
    });
    // Without an inspected row a number names nothing.
    cx.simulate_keystrokes("2");
    assert!(sent(&view, cx, PANE).is_empty());
    // From a row after it, K steps back to the one agent waiting.
    let done = row(&view, cx, State::Done);
    click(cx, format!("overview-row-{done}"));
    cx.simulate_keystrokes("k");
    draw(cx);
    assert!(bounds(cx, format!("overview-answer-drawer-1-{pick}")).is_some());
    // Past the last answer nothing is sent.
    cx.simulate_keystrokes("4 2 1");
    draw(cx);
    assert_eq!(
        sent(&view, cx, PANE),
        [Command::AnswerQuestion {
            answers: vec!["Postgres".into()],
            permission: PermissionId(7),
        }]
    );
    assert!(bounds(cx, format!("overview-answer-sent-drawer-{pick}")).is_some());
}

#[gpui::test]
fn numbers_typed_in_a_field_answer_nothing(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, permission(4));
    let blocked = row(&view, cx, State::Blocked);
    click(cx, format!("overview-row-{blocked}"));
    assert!(bounds(cx, format!("overview-answer-drawer-0-{pick}")).is_some());
    click(cx, "overview-inspector-inline-input");
    cx.simulate_keystrokes("1 j");
    assert!(sent(&view, cx, PANE).is_empty());
}

#[gpui::test]
fn a_request_replaced_since_it_was_drawn_opens_the_chat(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, permission(4));
    let button = bounds(cx, format!("overview-answer-row-0-{pick}")).unwrap();
    // The same permission id, in a later run of the chat program.
    view.update(cx, |view, _| {
        ask(view, PANE, Cursor::new_epoch(), vec![permission(4)]);
    });
    cx.simulate_click(button.center(), Default::default());
    draw(cx);
    assert!(sent(&view, cx, PANE).is_empty());
    assert!(view.update(cx, |view, _| view.activity_section().is_none()));
}

#[gpui::test]
fn only_the_chat_decides_guests_and_several_choices(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, question(true));
    assert!(bounds(cx, format!("overview-asks-{pick}")).is_some());
    assert!(bounds(cx, format!("overview-answer-row-0-{pick}")).is_none());
    let guest = Permission {
        guest: Some(Box::new(GuestPrompt {
            guest: Guest::new("Bob", "tma"),
            text: "Try it".into(),
        })),
        ..permission(9)
    };
    view.update(cx, |view, _| {
        ask(view, PANE, Cursor::new_epoch(), vec![guest]);
    });
    tick(&view, cx);
    assert!(bounds(cx, format!("overview-asks-{pick}")).is_none());
}

#[gpui::test]
fn a_herdr_2_chat_is_answered_from_its_row(cx: &mut gpui::TestAppContext) {
    let (view, cx) = window(cx);
    let terminal = TerminalId::new("t1").unwrap();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.core_terminals.show_for_test(
                TabId::test(7),
                Panes::single(terminal.clone()),
                false,
                vec![TerminalInfo {
                    agent: AgentStatus::Blocked,
                    cwd: Some("/work/herdr".into()),
                    foreground: Some(Process {
                        argv: vec!["claude".into()],
                        name: "claude".into(),
                        pid: 4,
                    }),
                    id: terminal.clone(),
                    labels: Default::default(),
                    name: None,
                    reporter: None,
                    state: RunState::Running,
                    title: Some("Fix the tests".into()),
                }],
            );
            attach(
                view,
                "core:t1",
                Surface::Core(terminal.clone()),
                vec![permission(4)],
            );
            view.show_activity_panel(ActivityPanel::Overview, window, cx);
        })
    });
    tick(&view, cx);
    let pick = view.update(cx, |view, cx| {
        let rows = view.overview_rows(cx);
        let row = rows
            .iter()
            .find(|row| matches!(row.open, Open::Core { .. }))
            .unwrap();
        row.pick().selector()
    });
    click(cx, format!("overview-answer-row-2-{pick}"));
    assert_eq!(
        sent(&view, cx, "core:t1"),
        [Command::Answer {
            option: "no".into(),
            permission: PermissionId(4),
        }]
    );
}
