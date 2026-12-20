use super::*;

#[test]
fn a_chat_pane_reads_as_one_line() {
    let mut chat = crate::control::protocol::chat::ChatInfo {
        creator_pane_id: None,
        backend: None,
        service: None,
        pane_id: "w1:p1".into(),
        agent: "Claude".into(),
        status: "working".into(),
        attached: true,
        shown: true,
        permissions: 1,
        queued: 2,
        model: None,
        context: None,
        input_mode: crate::control::protocol::chat::InputMode::Chat,
        session_id: None,
    };
    assert_eq!(
        chat::describe(&chat),
        "w1:p1  Claude  working  chat view  1 waiting for permission  2 queued"
    );
    chat.creator_pane_id = Some("core:t7".into());
    assert!(chat::describe(&chat).ends_with("created by core:t7"));
    chat.creator_pane_id = None;
    chat.input_mode = crate::control::protocol::chat::InputMode::ReadOnly;
    assert!(chat::describe(&chat).contains("read-only"));
    chat.input_mode = crate::control::protocol::chat::InputMode::Chat;
    chat.attached = false;
    chat.shown = false;
    chat.permissions = 0;
    chat.queued = 0;
    assert_eq!(
        chat::describe(&chat),
        "w1:p1  Claude  working (reconnecting)  terminal"
    );
}

#[test]
fn chat_help_explains_the_single_tab_launch() {
    let text = help::usage(Some("chat"));
    assert!(text.contains("--new-space NAME"));
    assert!(text.contains("only tab"));
}

#[test]
fn chat_push_help_covers_launch_and_existing_workers() {
    let text = help::usage(Some("chat"));
    assert!(text.contains("chat push [on|off] [--pane ID]"));
    assert!(text.contains("--no-push"));
}
