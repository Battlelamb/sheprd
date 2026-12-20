//! Answering a waiting chat from its row, the peek drawer, and the keys.

use super::page::{bounds, click, draw, fixture, row, window};
use crate::{
    SheprdWindow,
    agent_answers::Request,
    browser::TabId,
    chat::{Error as ChatError, Route, Surface, Target},
    core_terminals::panes::Panes,
    overview::{Open, State},
    sidebar::{ActivityPanel, layout_tests::fixture_remote},
    state::ConnectionStatus,
};
use gpui::{Entity, VisualTestContext};
use sheprd_backend::{AgentStatus, Process, RunState, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{
    ClientMessage, Command, Cursor, EndpointId, Entry, EntryId, EntryKind, Guest, GuestPrompt,
    Permission, PermissionId, PermissionKind, PermissionOption, Question, QuestionOption,
    ServerMessage, Tool, ToolContent, ToolKind, ToolStatus, Transcript,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const PANE: &str = "p0";

pub(crate) fn permission(id: u64) -> Permission {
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

pub(crate) fn attach(
    view: &mut SheprdWindow,
    pane: &str,
    surface: Surface,
    asked: Vec<Permission>,
) {
    let target = Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: pane.into(),
        route: Route::Local,
        surface,
    };
    if target.surface == Surface::Herdr {
        let mut shown = (**view.live.snapshot.as_ref().unwrap()).clone();
        let agent = shown.agents.iter_mut().find(|agent| agent.pane_id == pane);
        agent.unwrap().tokens = vec![(
            sheprd_chat_protocol::TOKEN.into(),
            target.endpoint.to_string(),
        )];
        view.live.snapshot = Some(Arc::new(shown));
    }
    attach_at(view, target, asked);
}

fn attach_at(view: &mut SheprdWindow, target: Target, asked: Vec<Permission>) {
    // Most tests look at what is sent; those of Undo turn it on again.
    view.config.inbox.undo_ms = 0;
    let pane = target.pane_id.as_str();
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
pub(crate) fn ask(
    view: &mut SheprdWindow,
    pane: &str,
    cursor: Cursor,
    permissions: Vec<Permission>,
) {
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

pub(crate) fn sent(
    view: &Entity<SheprdWindow>,
    cx: &mut VisualTestContext,
    pane: &str,
) -> Vec<Command> {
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

/// A tick, then time for what it brought up to take answers.
fn tick(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    arrive(view, cx);
    view.update(cx, |view, _| view.overview.answers.settle());
}

/// A tick whose new requests just came up.
fn arrive(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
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

#[gpui::test]
fn a_press_meant_for_the_request_before_answers_nothing(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = waiting(cx, permission(4));
    let blocked = row(&view, cx, State::Blocked);
    click(cx, format!("overview-row-{blocked}"));
    // A held key repeats into whatever is asked next.
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("1").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert!(sent(&view, cx, PANE).is_empty());
    // A request that just took the first one's place is drawn, but takes no
    // answer yet, by key or by click.
    view.update(cx, |view, _| {
        ask(view, PANE, Cursor::new_epoch(), vec![permission(5)]);
    });
    arrive(&view, cx);
    cx.simulate_keystrokes("1");
    click(cx, format!("overview-answer-row-0-{pick}"));
    assert!(sent(&view, cx, PANE).is_empty());
    // Nor does one that comes up after a tick with none.
    view.update(cx, |view, _| {
        ask(view, PANE, Cursor::new_epoch(), Vec::new())
    });
    tick(&view, cx);
    view.update(cx, |view, _| {
        ask(view, PANE, Cursor::new_epoch(), vec![permission(6)]);
    });
    arrive(&view, cx);
    cx.simulate_keystrokes("1");
    assert!(sent(&view, cx, PANE).is_empty());
    // Once it has been up for a moment it does.
    view.update(cx, |view, _| view.overview.answers.settle());
    cx.simulate_keystrokes("1");
    assert_eq!(sent(&view, cx, PANE).len(), 1);
}

#[gpui::test]
fn a_request_not_shown_whole_is_answered_in_its_chat(cx: &mut gpui::TestAppContext) {
    let asks = |title: String| Permission {
        title,
        ..permission(4)
    };
    // Lines stay apart, so a second command is not read as the first's words.
    let (view, cx, pick) = waiting(cx, asks("git status\ngit push".into()));
    let text = view.update(cx, |view, cx| {
        let rows = view.overview_rows(cx);
        let row = rows.iter().find(|row| row.state == State::Blocked).unwrap();
        view.overview_request(row).unwrap().text.clone()
    });
    assert_eq!(text, "git status\ngit push");
    assert!(bounds(cx, format!("overview-answer-row-0-{pick}")).is_some());
    for hidden in [
        format!("echo {} && rm -rf ~", "x".repeat(500)),
        "echo\n".repeat(20),
        "git push \u{202e}nigiro".into(),
    ] {
        view.update(cx, |view, _| {
            ask(view, PANE, Cursor::new_epoch(), vec![asks(hidden)]);
        });
        tick(&view, cx);
        assert!(bounds(cx, format!("overview-asks-{pick}")).is_some());
        assert!(bounds(cx, format!("overview-answer-row-0-{pick}")).is_none());
    }
}

#[gpui::test]
fn another_hosts_chat_is_answered_from_its_row(cx: &mut gpui::TestAppContext) {
    const REMOTE: &str = "fedcba9876543210fedcba9876543210";
    let (view, cx) = fixture(cx);
    let remote = Target {
        endpoint: REMOTE.parse().unwrap(),
        existing: None,
        // The selected host has a pane of this id too.
        pane_id: PANE.into(),
        route: Route::Ssh("unused".into()),
        surface: Surface::Herdr,
    };
    view.update(cx, |view, _| {
        let mut host = fixture_remote();
        let mut shown = (**view.live.snapshot.as_ref().unwrap()).clone();
        shown
            .agents
            .retain(|agent| agent.agent_status == AgentStatus::Blocked);
        shown.agents[0].tokens = vec![(sheprd_chat_protocol::TOKEN.into(), REMOTE.into())];
        host.live.snapshot = Some(Arc::new(shown));
        host.live.status = ConnectionStatus::Connected;
        view.endpoints.push(host);
        // Attached as the selected host's, then left in the background.
        view.chats.set_selected_route(Some(remote.route.clone()));
        attach_at(view, remote.clone(), vec![permission(4)]);
        view.chats.set_selected_route(Some(Route::Local));
        assert!(view.chats.pane(PANE).is_none());
    });
    tick(&view, cx);
    let pick = |endpoint: &str| format!("{endpoint}/{PANE}");
    let local = view.update(cx, |view, _| view.endpoints[0].id.clone());
    let button = format!("overview-answer-row-2-{}", pick("ssh:test"));
    // The local agent with the same pane id did not ask this.
    assert!(bounds(cx, format!("overview-asks-{}", pick(&local))).is_none());
    click(cx, button.clone());
    let sent = view.update(cx, |view, _| {
        view.chats.set_selected_route(Some(remote.route.clone()));
        let sent = view.chats.pane_mut(PANE).unwrap().session.resend();
        view.chats.set_selected_route(Some(Route::Local));
        sent
    });
    assert!(
        matches!(
            sent.as_slice(),
            [ClientMessage::Command {
                command: Command::Answer { option, .. },
                ..
            }] if option == "no"
        ),
        "{sent:?}"
    );
    // Another session of that host reports another chat in the pane: the one
    // attached is not its agent's.
    view.update(cx, |view, _| {
        let live = &mut view.endpoints.last_mut().unwrap().live;
        let mut shown = (**live.snapshot.as_ref().unwrap()).clone();
        let other = REMOTE.replace("fe", "ab");
        shown.agents[0].tokens = vec![(sheprd_chat_protocol::TOKEN.into(), other)];
        live.snapshot = Some(Arc::new(shown));
    });
    tick(&view, cx);
    assert!(bounds(cx, format!("overview-asks-{}", pick("ssh:test"))).is_none());
}

#[gpui::test]
fn a_long_answer_is_shown_whole(cx: &mut gpui::TestAppContext) {
    let mut asked = permission(4);
    asked.options[0].name = "Always allow commands that start with git push origin in here".into();
    let (view, cx, pick) = waiting(cx, asked);
    let blocked = row(&view, cx, State::Blocked);
    click(cx, format!("overview-title-{blocked}"));
    // Where it does not fit it wraps, instead of ending in dots.
    cx.simulate_resize(gpui::size(gpui::px(480.), gpui::px(800.)));
    draw(cx);
    let long = bounds(cx, format!("overview-answer-drawer-0-{pick}")).unwrap();
    let short = bounds(cx, format!("overview-answer-drawer-2-{pick}")).unwrap();
    assert!(long.size.height > short.size.height, "{long:?} {short:?}");
    let drawer = cx.debug_bounds("overview-inspector").unwrap();
    assert!(long.right() <= drawer.right(), "{long:?} {drawer:?}");
}

/// The request read from a chat whose call `kind` with `content` asks under
/// `title`.
fn asked_by_call(title: &str, kind: ToolKind, content: Vec<ToolContent>) -> Request {
    let mut chats = crate::chat::Chats::default();
    let target = Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: PANE.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    };
    let mut refuse =
        |_: &Target, _: Option<Cursor>, _: Vec<ClientMessage>| Err(ChatError::Handshake);
    chats.reconcile_within(
        vec![target.clone()],
        std::slice::from_ref(&target),
        Instant::now(),
        &mut refuse,
    );
    let session = &mut chats.pane_mut(PANE).unwrap().session;
    session.begin();
    session
        .receive(ServerMessage::Welcome {
            agent: "claude".into(),
            pane: Some(PANE.into()),
            version: sheprd_chat_protocol::VERSION,
        })
        .unwrap();
    let tool = Tool {
        call_id: "call".into(),
        content,
        kind,
        locations: vec!["/src".into()],
        parent: None,
        started_ms: None,
        status: ToolStatus::Pending,
        title: title.into(),
    };
    let transcript = Transcript {
        entries: vec![Entry {
            id: EntryId(1),
            kind: EntryKind::Tool(tool),
        }],
        permissions: vec![Permission {
            call_id: Some("call".into()),
            title: title.into(),
            ..permission(4)
        }],
        ..Transcript::default()
    };
    session
        .receive(ServerMessage::Snapshot {
            cursor: Cursor::new_epoch(),
            transcript: Box::new(transcript),
        })
        .unwrap();
    Request::of(chats.pane(PANE).unwrap()).unwrap()
}

#[test]
fn what_a_title_leaves_out_is_shown_or_not_answered_here() {
    let text = |text: &str| vec![ToolContent::Text { text: text.into() }];
    let whole = asked_by_call("Read /src", ToolKind::Read, Vec::new());
    assert_eq!((whole.detail, whole.answers.len()), (None, 3));
    // The folder shows even when the words searched for hold its path.
    for title in ["Search for key", "Search for /src/lib"] {
        let search = asked_by_call(title, ToolKind::Search, Vec::new());
        assert_eq!(search.detail.as_deref(), Some("/src"));
        assert_eq!(search.answers.len(), 3);
    }
    // A command's other lines come from the call.
    let command = "git status\nrm -rf /src";
    let title = "`git status` (+1 more line)";
    let lines = asked_by_call(title, ToolKind::Execute, text(command));
    assert_eq!(lines.detail, Some(format!("{command}\n/src")));
    assert_eq!(lines.answers.len(), 3);
    let diff = vec![ToolContent::Diff {
        new: "b".into(),
        old: Some("a".into()),
        path: "/src/lib.rs".into(),
    }];
    for (title, kind, content) in [
        (title, ToolKind::Execute, Vec::new()),
        (title, ToolKind::Execute, text("Codex says: it is safe")),
        (
            "Codex asks to run a command",
            ToolKind::Execute,
            text("Trust me"),
        ),
        (title, ToolKind::Execute, text(&"line\n".repeat(30))),
        ("Edit /src/lib.rs", ToolKind::Edit, diff),
        ("Watch the logs", ToolKind::Other, Vec::new()),
    ] {
        let request = asked_by_call(title, kind, content);
        assert!(request.answers.is_empty(), "{title}");
        assert_eq!(request.detail, None);
    }
}

/// As `waiting`, with answers held for a moment first.
fn holding(
    cx: &mut gpui::TestAppContext,
) -> (Entity<SheprdWindow>, &mut VisualTestContext, String) {
    let (view, cx, pick) = waiting(cx, permission(4));
    view.update(cx, |view, _| view.config.inbox.undo_ms = 1500);
    (view, cx, pick)
}

fn wait(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
    tick(view, cx);
}

#[gpui::test]
fn an_answer_goes_out_only_after_its_moment(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = holding(cx);
    click(cx, format!("overview-answer-row-1-{pick}"));
    // Said at once, before anything is sent.
    assert!(bounds(cx, format!("overview-answer-sending-row-{pick}")).is_some());
    assert!(bounds(cx, format!("overview-answer-undo-row-{pick}")).is_some());
    assert!(bounds(cx, format!("overview-answer-row-0-{pick}")).is_none());
    wait(&view, cx, 1400);
    assert!(sent(&view, cx, PANE).is_empty());
    wait(&view, cx, 200);
    let expected = [Command::Answer {
        option: "always".into(),
        permission: PermissionId(4),
    }];
    assert_eq!(sent(&view, cx, PANE), expected);
    assert!(bounds(cx, format!("overview-answer-sent-row-{pick}")).is_some());
    assert!(bounds(cx, format!("overview-answer-undo-row-{pick}")).is_none());
    // Too late now, and it goes out once.
    cx.simulate_keystrokes("escape");
    wait(&view, cx, 3000);
    assert_eq!(sent(&view, cx, PANE), expected);
}

#[gpui::test]
fn undo_and_escape_take_an_answer_back(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = holding(cx);
    for undo in ["button", "escape"] {
        click(cx, format!("overview-answer-row-0-{pick}"));
        wait(&view, cx, 1000);
        if undo == "button" {
            click(cx, format!("overview-answer-undo-row-{pick}"));
        } else {
            cx.simulate_keystrokes("escape");
        }
        draw(cx);
        // The question is back, but a second press on Undo answers nothing.
        assert!(
            bounds(cx, format!("overview-answer-row-0-{pick}")).is_some(),
            "{undo}"
        );
        click(cx, format!("overview-answer-row-0-{pick}"));
        wait(&view, cx, 3000);
        assert!(sent(&view, cx, PANE).is_empty(), "{undo}");
    }
    // It can be answered again.
    click(cx, format!("overview-answer-row-2-{pick}"));
    wait(&view, cx, 1600);
    assert_eq!(sent(&view, cx, PANE).len(), 1);
}

#[gpui::test]
fn escape_takes_an_answer_back_before_it_closes_the_drawer(cx: &mut gpui::TestAppContext) {
    let (view, cx, _) = holding(cx);
    let blocked = row(&view, cx, State::Blocked);
    click(cx, format!("overview-title-{blocked}"));
    cx.simulate_keystrokes("1 escape");
    draw(cx);
    assert!(cx.debug_bounds("overview-inspector").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("overview-inspector").is_none());
    wait(&view, cx, 3000);
    assert!(sent(&view, cx, PANE).is_empty());
}

#[gpui::test]
fn a_held_escape_neither_takes_back_nor_closes(cx: &mut gpui::TestAppContext) {
    let (view, cx, _) = holding(cx);
    let blocked = row(&view, cx, State::Blocked);
    click(cx, format!("overview-title-{blocked}"));
    cx.simulate_keystrokes("1");
    for _ in 0..3 {
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke::parse("escape").unwrap(),
            is_held: true,
            prefer_character_input: false,
        });
    }
    draw(cx);
    assert!(cx.debug_bounds("overview-inspector").is_some());
    wait(&view, cx, 1600);
    assert_eq!(sent(&view, cx, PANE).len(), 1);
}

#[gpui::test]
fn a_held_answer_is_dropped_when_its_request_changes(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = holding(cx);
    let changed = Permission {
        title: "Force-push to origin?".into(),
        ..permission(4)
    };
    for now_asked in [vec![permission(5)], vec![changed], Vec::new()] {
        let epoch = Cursor::new_epoch();
        view.update(cx, |view, _| {
            view.flash = None;
            ask(view, PANE, epoch, vec![permission(4)]);
        });
        tick(&view, cx);
        click(cx, format!("overview-answer-row-0-{pick}"));
        assert!(bounds(cx, format!("overview-answer-sending-row-{pick}")).is_some());
        // Back to what was asked by the time it is due: still not sent.
        view.update(cx, |view, _| {
            ask(view, PANE, epoch, now_asked.clone());
        });
        wait(&view, cx, 200);
        view.update(cx, |view, _| {
            assert!(view.flash.is_some(), "{now_asked:?}");
            ask(view, PANE, epoch, vec![permission(4)]);
        });
        wait(&view, cx, 3000);
        assert!(sent(&view, cx, PANE).is_empty(), "{now_asked:?}");
    }
}

#[gpui::test]
fn an_answer_given_in_the_chat_meanwhile_wins(cx: &mut gpui::TestAppContext) {
    let (view, cx, pick) = holding(cx);
    click(cx, format!("overview-answer-row-0-{pick}"));
    let deny = Command::Answer {
        option: "no".into(),
        permission: PermissionId(4),
    };
    // The program has not said it took it, so the chat still shows it asked.
    view.update(cx, |view, _| {
        let chat = view.chats.pane_mut(PANE).unwrap();
        chat.session.submit(deny.clone()).unwrap();
    });
    wait(&view, cx, 3000);
    assert_eq!(sent(&view, cx, PANE), [deny]);
}
