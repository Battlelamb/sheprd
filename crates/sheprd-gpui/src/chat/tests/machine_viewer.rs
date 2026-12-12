//! The virtual machine viewer draws in the conversation, under the call that
//! used the machine, and stays on one machine while an agent drives several.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::{
    chat::view::machine_shown_for_test,
    machine::live::{self, ActionKind},
};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use sheprd_chat_protocol::{Tool, ToolKind, ToolStatus};
use sheprd_client::ConnectTarget;

fn call(id: u64, title: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Tool(Tool {
            call_id: format!("call-{id}"),
            content: Vec::new(),
            kind: ToolKind::Execute,
            locations: Vec::new(),
            parent: None,
            started_ms: None,
            status: ToolStatus::Completed,
            title: title.to_owned(),
        }),
    }
}

/// The agent acts on a machine borrowed from another computer, which needs no
/// virtual machine to run here.
fn act(name: &str, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        live::note_action(
            Some("w1:p1".into()),
            name.to_owned(),
            Some(("studio".into(), "Studio".into())),
            ActionKind::Exec,
            "Running sh".into(),
            cx,
        );
    });
}

fn shown(view: &gpui::Entity<crate::SheprdWindow>, cx: &mut VisualTestContext) -> Option<String> {
    view.update(cx, |_, cx| machine_shown_for_test("w1:p1", cx))
}

#[gpui::test]
fn the_viewer_sits_in_the_conversation_and_stays_on_one_machine(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let entries = vec![
        agent(1, "Preparing both machines."),
        call(2, "prepare.py one two"),
    ];
    let _stream = attach_with(&view, &program, snapshot(cursor(1, 0), entries), cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-vm-panel").is_none());

    act("one", cx);
    poll(&view, &program, cx);
    poll(&view, &program, cx);
    let panel = cx.debug_bounds("chat-vm-panel").unwrap();
    let row = view
        .read_with(cx, |view, _| {
            let list = &view.chats.pane("w1:p1").unwrap().list;
            list.bounds_for_item(1)
        })
        .unwrap();
    assert!(
        panel.top() >= row.top() && panel.bottom() <= row.bottom(),
        "{panel:?} is not in the call's row {row:?}"
    );
    assert!(cx.debug_bounds("chat-vm-sw-two").is_none());

    for _ in 0..3 {
        for name in ["two", "one"] {
            act(name, cx);
            poll(&view, &program, cx);
            assert_eq!(shown(&view, cx).as_deref(), Some("one"));
        }
    }

    // The other machine is one click away, and then stays.
    poll(&view, &program, cx);
    let two = cx.debug_bounds("chat-vm-sw-two").unwrap();
    cx.simulate_click(two.center(), Modifiers::none());
    poll(&view, &program, cx);
    assert_eq!(shown(&view, cx).as_deref(), Some("two"));
    act("one", cx);
    poll(&view, &program, cx);
    assert_eq!(shown(&view, cx).as_deref(), Some("two"));

    // Closed by the person, it stays closed while the agent works on.
    let close = cx.debug_bounds("chat-vm-close").unwrap();
    cx.simulate_click(close.center(), Modifiers::none());
    act("two", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-vm-panel").is_none());

    // Also once the chat turns to another machine, and back.
    for name in ["one", "two"] {
        cx.update(|_, cx| live::pick_machine("w1:p1", name, Some("studio"), cx));
        act(name, cx);
        poll(&view, &program, cx);
        poll(&view, &program, cx);
        assert_eq!(shown(&view, cx), None);
        assert!(cx.debug_bounds("chat-vm-panel").is_none());
    }

    // The pill opens it again.
    let pill = cx.debug_bounds("chat-vm-toggle").unwrap();
    cx.simulate_click(pill.center(), Modifiers::none());
    poll(&view, &program, cx);
    assert_eq!(shown(&view, cx).as_deref(), Some("two"));
}
