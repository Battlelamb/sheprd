//! Previous suggested replies remain available after choosing one.
use super::{
    overlay::{attach_with, open, poll},
    *,
};
use gpui::{Modifiers, TestAppContext};
use sheprd_client::ConnectTarget;

#[gpui::test]
fn picking_an_alternative_drafts_it_and_only_a_second_enter_sends(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let entries = vec![
        agent(1, "Done.\n::next Commit\n::next Run tests"),
        Entry {
            id: EntryId(2),
            kind: EntryKind::User {
                text: "Commit".into(),
                files: 0,
                note: None,
                guest: None,
            },
        },
        agent(3, "Committed.\n::next Push"),
    ];
    let mut stream = attach_with(&view, &program, snapshot(cursor(1, 0), entries), cx);
    poll(&view, &program, cx);
    cx.simulate_input("/suggestions");
    cx.simulate_keystrokes("enter");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-suggestions-popover").is_some());
    assert!(cx.debug_bounds("chat-suggestion-2").is_some());
    assert!(cx.debug_bounds("chat-next-steps").is_none());
    cx.simulate_input("TESTS");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-suggestion-1").is_none());
    cx.simulate_keystrokes("enter");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-suggestions-popover").is_none());
    view.read_with(cx, |view, cx| {
        let chat = view.chats.pane("w1:p1").unwrap();
        assert_eq!(chat.composer.as_ref().unwrap().read(cx).text(), "Run tests");
    });
    cx.simulate_input(" again");
    cx.simulate_keystrokes("enter");
    match read(&mut stream) {
        Some(ClientMessage::Command {
            command: sheprd_chat_protocol::Command::Prompt { text, .. },
            ..
        }) => assert_eq!(text, "Run tests again"),
        other => panic!("expected the edited prompt, got {other:?}"),
    }
}

#[gpui::test]
fn empty_history_opens_from_the_slash_list_and_escape_returns_focus(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(
        &view,
        &program,
        snapshot(cursor(1, 0), vec![agent(1, "Ready.")]),
        cx,
    );
    poll(&view, &program, cx);
    cx.simulate_input("/sugg");
    poll(&view, &program, cx);
    let row = cx.debug_bounds("chat-suggestions-completion").unwrap();
    cx.simulate_click(row.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-suggestions-none").is_some());
    cx.simulate_keystrokes("escape");
    cx.simulate_input("Hello");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-suggestions-popover").is_none());
    view.read_with(cx, |view, cx| {
        let chat = view.chats.pane("w1:p1").unwrap();
        assert_eq!(chat.composer.as_ref().unwrap().read(cx).text(), "Hello");
    });
}

#[gpui::test]
fn the_send_button_opens_history_and_clicking_a_dismissed_choice_drafts_it(
    cx: &mut TestAppContext,
) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(
        &view,
        &program,
        snapshot(
            cursor(1, 0),
            vec![agent(1, "::next Commit\n::next Run tests")],
        ),
        cx,
    );
    let dismiss = cx.debug_bounds("chat-next-dismiss").unwrap();
    cx.simulate_click(dismiss.center(), Modifiers::default());
    cx.simulate_input("/suggestions");
    poll(&view, &program, cx);
    let send = cx.debug_bounds("chat-send").unwrap();
    cx.simulate_click(send.center(), Modifiers::default());
    poll(&view, &program, cx);
    let row = cx.debug_bounds("chat-suggestion-1").unwrap();
    cx.simulate_click(row.center(), Modifiers::default());
    poll(&view, &program, cx);
    view.read_with(cx, |view, cx| {
        let chat = view.chats.pane("w1:p1").unwrap();
        assert_eq!(chat.composer.as_ref().unwrap().read(cx).text(), "Run tests");
    });
}
