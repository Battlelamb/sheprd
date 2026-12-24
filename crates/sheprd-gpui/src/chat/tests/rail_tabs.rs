//! The agent's tabs in the rail: Context comes first, a tab runs its
//! component when brought to the front, ✕ closes it with an undo, and +
//! opens an empty tab without asking the agent anything.

use super::{
    luau::until,
    overlay::{attach_with, open, poll},
    *,
};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use sheprd_chat_protocol::{Command, RailTab, RailTabs, sha256_hex};
use sheprd_client::ConnectTarget;

const SOURCE: &str = "local ui = require(\"@sheprd/ui\")\n\
return sheprd.mod {\n\
  init = function() return { count = 0 } end,\n\
  update = function(state, msg)\n\
    if msg == \"add\" then state.count += 1 end\n\
    return state\n\
  end,\n\
  view = function(state)\n\
    return ui.row {\n\
      ui.text(\"Count \" .. state.count),\n\
      ui.button { id = \"tab-add\", label = \"Add\", msg = \"add\" },\n\
    }\n\
  end,\n\
}";

fn with_tab() -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "The benchmark is in a tab.")];
    transcript.rail_tabs = RailTabs {
        on: true,
        open: vec![RailTab {
            id: "bench".to_owned(),
            title: "Bench".to_owned(),
            version: 1,
            hash: sha256_hex(SOURCE.as_bytes()),
        }],
        closed: Vec::new(),
    };
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

fn click(selector: &'static str, cx: &mut VisualTestContext) {
    let Some(bounds) = cx.debug_bounds(selector) else {
        panic!("{selector} is not drawn");
    };
    cx.simulate_click(bounds.center(), Modifiers::default());
}

#[gpui::test]
fn a_tab_runs_its_component_in_front_and_closes_with_an_undo(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, with_tab(), cx);
    assert!(cx.debug_bounds("chat-rail-tab-context").is_some());
    assert!(cx.debug_bounds("chat-rail-tab-bench").is_some());
    assert!(
        cx.debug_bounds("chat-rail-tabs-off").is_some(),
        "the tabs are on"
    );
    assert!(
        cx.debug_bounds("chat-rail-tab-close-bench").is_none(),
        "only the tab in front shows its close"
    );

    click("chat-rail-tab-bench", cx);
    poll(&view, &program, cx);
    assert!(
        cx.debug_bounds("tab-add").is_none(),
        "the tab waits for its source"
    );
    let load = std::iter::from_fn(|| read(&mut stream)).find_map(|message| match message {
        ClientMessage::Command {
            command: Command::LoadRailTab { id: tab },
            id,
        } => Some((tab, id)),
        _ => None,
    });
    let Some((tab, id)) = load else {
        panic!("the front tab's source is asked for");
    };
    assert_eq!(tab, "bench");
    send(
        &mut stream,
        &ServerMessage::RailTabSource {
            id,
            tab,
            hash: sha256_hex(SOURCE.as_bytes()),
            source: Some(SOURCE.to_owned()),
        },
    );
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("tab-add").is_some()
    });
    assert!(
        cx.debug_bounds("chat-rail-customize").is_none(),
        "Sections belongs to the Context"
    );

    click("chat-rail-tab-close-bench", cx);
    poll(&view, &program, cx);
    let closed = std::iter::from_fn(|| read(&mut stream)).find_map(|message| match message {
        ClientMessage::Command {
            command: Command::CloseRailTab { id },
            ..
        } => Some(id),
        _ => None,
    });
    assert_eq!(closed.as_deref(), Some("bench"));
    assert!(
        cx.debug_bounds("chat-rail-customize").is_some(),
        "back on Context"
    );
}

#[gpui::test]
fn plus_opens_an_empty_tab_and_asks_nothing(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, with_tab(), cx);
    click("chat-rail-tab-add", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-tab-blank").is_some());
    assert!(cx.debug_bounds("chat-rail-tab-blank-empty").is_some());

    click("chat-rail-tab-close-blank", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-tab-blank").is_none());
    assert!(
        cx.debug_bounds("chat-rail-customize").is_some(),
        "back on Context"
    );
    // Turning the tabs off marks the end of what + could have sent.
    click("chat-rail-tabs-off", cx);
    poll(&view, &program, cx);
    let mut sent = Vec::new();
    while !matches!(sent.last(), Some(Command::SetRailTabs { on: false })) {
        if let Some(ClientMessage::Command { command, .. }) = read(&mut stream) {
            sent.push(command);
        }
    }
    assert!(
        matches!(sent.first(), Some(Command::SetRailTabs { on: true })),
        "{sent:?}"
    );
    assert!(
        !sent
            .iter()
            .any(|command| matches!(command, Command::Prompt { .. })),
        "{sent:?}"
    );
}

/// The next `count` commands that turn tabs on or off or close one.
fn tab_commands(stream: &mut Peer, count: usize) -> Vec<Command> {
    let mut sent = Vec::new();
    while sent.len() < count {
        if let Some(ClientMessage::Command { command, .. }) = read(stream)
            && matches!(
                command,
                Command::SetRailTabs { .. } | Command::CloseRailTab { .. }
            )
        {
            sent.push(command);
        }
    }
    sent
}

#[gpui::test]
fn the_empty_tab_keeps_the_tabs_on(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let ServerMessage::Snapshot {
        cursor,
        mut transcript,
    } = with_tab()
    else {
        panic!("with_tab is a snapshot");
    };
    // As after another client turned the tabs off.
    transcript.rail_tabs.on = false;
    let mut stream = attach_with(
        &view,
        &program,
        ServerMessage::Snapshot { cursor, transcript },
        cx,
    );
    click("chat-rail-tab-add", cx);
    poll(&view, &program, cx);
    click("chat-rail-tab-blank", cx);
    poll(&view, &program, cx);
    click("chat-rail-tab-bench", cx);
    poll(&view, &program, cx);
    click("chat-rail-tab-close-bench", cx);
    poll(&view, &program, cx);
    // Closed too before the program answers, the empty tab turns them off.
    click("chat-rail-tab-blank", cx);
    poll(&view, &program, cx);
    click("chat-rail-tab-close-blank", cx);
    poll(&view, &program, cx);
    let sent = tab_commands(&mut stream, 6);
    assert!(
        matches!(
            sent.as_slice(),
            [
                Command::SetRailTabs { on: true },
                Command::SetRailTabs { on: true },
                Command::CloseRailTab { .. },
                Command::SetRailTabs { on: true },
                Command::SetRailTabs { on: true },
                Command::SetRailTabs { on: false },
            ]
        ),
        "{sent:?}"
    );
}

#[gpui::test]
fn a_rail_with_no_tabs_offers_one(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Hello.")];
    let _stream = attach_with(
        &view,
        &program,
        ServerMessage::Snapshot {
            cursor: cursor(1, 0),
            transcript: Box::new(transcript),
        },
        cx,
    );
    click("chat-rail-toggle", cx);
    poll(&view, &program, cx);
    click("chat-rail-empty-add-tab", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-tab-blank-empty").is_some());
}

#[gpui::test]
fn a_t3_chat_offers_no_plus(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let ServerMessage::Snapshot {
        cursor,
        mut transcript,
    } = with_tab()
    else {
        panic!("with_tab is a snapshot");
    };
    transcript.service = Some(sheprd_chat_protocol::ChatService::T3Code);
    let _stream = attach_with(
        &view,
        &program,
        ServerMessage::Snapshot { cursor, transcript },
        cx,
    );
    assert!(cx.debug_bounds("chat-rail-tab-bench").is_some());
    assert!(
        cx.debug_bounds("chat-rail-tab-add").is_none(),
        "T3 Code threads cannot write tabs"
    );
}
