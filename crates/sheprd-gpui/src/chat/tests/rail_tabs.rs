//! The agent's tabs in the rail: Context comes first, a tab runs its
//! component when brought to the front, ✕ closes it with an undo, and +
//! turns the tabs on and asks the agent for one.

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

/// The commands the chat got, skipping the attach's own.
fn commands(stream: &mut Peer) -> Vec<Command> {
    let mut commands = Vec::new();
    while let Some(message) = read(stream) {
        if let ClientMessage::Command { command, .. } = message {
            commands.push(command);
        }
        if commands.len() >= 2 {
            break;
        }
    }
    commands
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
fn plus_turns_the_tabs_on_and_asks_the_agent(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, with_tab(), cx);
    click("chat-rail-tab-add", cx);
    poll(&view, &program, cx);
    assert!(
        cx.debug_bounds("chat-rail-tab-asked").is_some(),
        "the tab to fill shows at once"
    );
    let sent = commands(&mut stream);
    assert!(
        matches!(sent.first(), Some(Command::SetRailTabs { on: true })),
        "{sent:?}"
    );
    assert!(
        matches!(sent.get(1), Some(Command::Prompt { text, .. }) if text.contains("tab")),
        "{sent:?}"
    );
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
