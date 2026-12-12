//! A Luau component an agent draws in a message: it runs, its controls
//! reach its `update`, and what it sends lands in the message box.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::SheprdWindow;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use sheprd_client::ConnectTarget;
use std::time::{Duration, Instant};

const COMPONENT: &str = "Pick one:\n```sheprd-luau\n\
local ui = require(\"@sheprd/ui\")\n\
return sheprd.mod {\n\
  init = function() return { count = 0 } end,\n\
  update = function(state, msg)\n\
    if msg == \"add\" then state.count += 1 end\n\
    if msg == \"pick\" then return state, { sheprd.send(\"Picked \" .. state.count) } end\n\
    return state\n\
  end,\n\
  view = function(state)\n\
    return ui.row {\n\
      ui.text(\"Count \" .. state.count),\n\
      ui.button { id = \"luau-add\", label = \"Add\", msg = \"add\" },\n\
      ui.button { id = \"luau-pick\", label = \"Pick\", msg = \"pick\" },\n\
    }\n\
  end,\n\
}\n```";

pub(super) fn said(text: &str) -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, text)];
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

/// Polls the chat until `done` holds, as the component runs on its own
/// thread; fails the test after a few seconds.
pub(super) fn until(
    view: &Entity<SheprdWindow>,
    program: &Program,
    cx: &mut VisualTestContext,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        poll(view, program, cx);
        poll(view, program, cx);
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "the component never got there");
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) fn composer(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        let pane = view.chats.panes().next().unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_string()
    })
}

#[gpui::test]
fn a_component_runs_in_its_message_and_answers_clicks(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, said(COMPONENT), cx);
    assert!(cx.debug_bounds("chat-luau-1").is_some());
    until(&view, &program, cx, |cx| {
        cx.debug_bounds("chat-luau-view").is_some()
    });
    let shown = |cx: &mut VisualTestContext| {
        view.read_with(cx, |view, _| {
            let chat = view.chats.panes().next().unwrap();
            let source = match &*chat.prepared.body(EntryId(1)).unwrap() {
                crate::chat::prepared::Body::Message(parts) => match &parts[1] {
                    crate::chat::prepared::Part::Luau { code } => code.source.clone(),
                    other => panic!("a component, got {other:?}"),
                },
                _ => panic!("a message"),
            };
            chat.widgets.luau.show((EntryId(1), 1), &source)
        })
    };
    let count = |cx: &mut VisualTestContext| match shown(cx) {
        crate::chat::widgets::luau::Shown::Drawn(Some(sheprd_mods::Node::Row(row))) => {
            match &row.children[0] {
                sheprd_mods::Node::Text(text) => text.text.clone(),
                other => panic!("text, got {other:?}"),
            }
        }
        other => panic!("a drawn row, got {other:?}"),
    };
    assert_eq!(count(cx), "Count 0");
    let click = |selector: &'static str, cx: &mut VisualTestContext| {
        let button = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(button.center(), Modifiers::default());
    };
    click("luau-add", cx);
    until(&view, &program, cx, |cx| count(cx) == "Count 1");
    assert_eq!(composer(&view, cx), "");
    click("luau-pick", cx);
    until(&view, &program, cx, |cx| !composer(&view, cx).is_empty());
    assert_eq!(
        composer(&view, cx),
        "The component sent a result: \"Picked 1\""
    );
}
