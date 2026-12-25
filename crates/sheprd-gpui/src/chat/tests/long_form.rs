//! The composer grows into a long-form Markdown editor: its button beside
//! the microphone opens it over most of the chat, Enter starts a new line,
//! the toolbar writes Markdown around the selection, Preview renders the
//! draft, Command-Enter sends and folds it, and Escape folds it back with
//! the text kept.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use gpui::{Modifiers, TestAppContext};
use sheprd_chat_protocol::Command;
use sheprd_client::ConnectTarget;

fn idle() -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Hi.")];
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

fn prompt_text(stream: &mut Peer) -> String {
    match read(stream) {
        Some(ClientMessage::Command {
            command: Command::Prompt { text, .. },
            ..
        }) => text,
        other => panic!("a prompt, got {other:?}"),
    }
}

fn composer_text(
    view: &gpui::Entity<crate::SheprdWindow>,
    cx: &mut gpui::VisualTestContext,
) -> String {
    view.read_with(cx, |view, cx| {
        let pane = view.chats.panes().next().unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_owned()
    })
}

fn click(id: &'static str, cx: &mut gpui::VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

fn send_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

#[gpui::test]
fn the_expand_button_grows_the_composer_over_the_chat(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    // Beside the microphone, on the send button's row.
    let button = cx.debug_bounds("chat-long-form").unwrap();
    let send = cx.debug_bounds("chat-send").unwrap();
    assert!((button.center().y - send.center().y).abs() < gpui::px(2.));
    assert!(button.origin.x < send.origin.x);
    assert!(cx.debug_bounds("chat-long-form-write").is_none());

    cx.simulate_input("first");
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    let chat = cx.debug_bounds("chat-view").unwrap();
    let editor = cx.debug_bounds("chat-long-form-editor").unwrap();
    assert!(
        editor.size.height > chat.size.height * 0.5,
        "the editor takes most of the pane: {editor:?} in {chat:?}"
    );
    let field = cx.debug_bounds("chat-long-form-field").unwrap();
    let typed = cx.debug_bounds("chat-field").unwrap();
    assert!(
        typed.size.height > field.size.height * 0.9,
        "the field fills the editor"
    );

    // Enter starts a new line rather than sending.
    cx.simulate_keystrokes("enter");
    cx.simulate_input("second");
    assert_eq!(composer_text(&view, cx), "first\nsecond");

    // Escape folds it back and keeps the draft.
    cx.simulate_keystrokes("escape");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-write").is_none());
    assert_eq!(composer_text(&view, cx), "first\nsecond");

    // Command-Enter sends from the editor and folds it.
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    cx.simulate_keystrokes(send_key());
    assert_eq!(prompt_text(&mut stream), "first\nsecond");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-write").is_none());
    assert_eq!(composer_text(&view, cx), "");
}

#[gpui::test]
fn the_toolbar_writes_markdown_and_preview_renders_it(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    cx.simulate_input("plan");
    click("chat-long-form-heading", cx);
    assert_eq!(composer_text(&view, cx), "## plan");
    cx.simulate_keystrokes(crate::actions::HISTORY_KEYS[0]);
    assert_eq!(composer_text(&view, cx), "plan");
    cx.simulate_keystrokes(crate::actions::HISTORY_KEYS[1]);
    assert_eq!(composer_text(&view, cx), "## plan");
    cx.simulate_keystrokes("enter");
    click("chat-long-form-bold", cx);
    cx.simulate_input("loud");
    assert_eq!(composer_text(&view, cx), "## plan\n**loud**");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-words").is_some());

    click("chat-long-form-preview", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-rendered").is_some());
    assert!(cx.debug_bounds("chat-long-form-field").is_none());
    click("chat-long-form-write", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-field").is_some());
    // The keyboard is back in the field, the caret where it was.
    cx.simulate_input("er");
    assert_eq!(composer_text(&view, cx), "## plan\n**louder**");
}

const TOOLS: [&str; 8] = [
    "chat-long-form-heading",
    "chat-long-form-bold",
    "chat-long-form-italic",
    "chat-long-form-code",
    "chat-long-form-bullets",
    "chat-long-form-numbers",
    "chat-long-form-link",
    "chat-long-form-code-block",
];

#[gpui::test]
fn a_narrow_pane_keeps_the_toolbar_on_one_row_with_the_rest_under_more(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    // A narrow reading column, as a narrow pane gives.
    view.update(cx, |view, _| view.config.chat.max_width = 330);
    poll(&view, &program, cx);
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    cx.simulate_input("words to save");
    poll(&view, &program, cx);
    // The toolbar is measured in one frame and fitted in the next.
    poll(&view, &program, cx);
    let editor = cx.debug_bounds("chat-long-form-editor").unwrap();
    let write = cx.debug_bounds("chat-long-form-write").unwrap();
    let more = cx.debug_bounds("chat-long-form-more").expect("a … button");
    let shown: Vec<_> = TOOLS
        .iter()
        .filter_map(|id| cx.debug_bounds(id).map(|bounds| (*id, bounds)))
        .collect();
    assert!(!shown.is_empty() && shown.len() < TOOLS.len(), "{shown:?}");
    for (id, bounds) in shown.iter().chain([&("more", more)]) {
        assert!(
            (bounds.center().y - write.center().y).abs() < gpui::px(4.),
            "{id} on the tabs' row"
        );
        assert!(
            editor.contains(&bounds.bottom_right()),
            "{id} inside the editor"
        );
    }
    // The rest open from the … button, and one applies its mark.
    click("chat-long-form-more", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-more-menu").is_some());
    for id in &TOOLS[shown.len()..] {
        assert!(cx.debug_bounds(id).is_some(), "{id} in the menu");
    }
    click("chat-long-form-code-block", cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-more-menu").is_none());
    assert_eq!(composer_text(&view, cx), "```\nwords to save\n```");
}

#[gpui::test]
fn a_wide_pane_shows_every_toolbar_button_without_more(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    for id in TOOLS {
        assert!(cx.debug_bounds(id).is_some(), "{id}");
    }
    assert!(cx.debug_bounds("chat-long-form-more").is_none());
}

#[gpui::test]
fn the_preview_says_where_it_stops_for_a_draft_too_long(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    let long = "line\n".repeat(5000);
    let lines = view.read_with(cx, |view, _| {
        let pane = view.chats.panes().next().unwrap();
        pane.long_form.preview(&long)
    });
    let last = lines.last().unwrap();
    assert_eq!(last.kind, crate::release_notes::Kind::Quote);
    assert_eq!(last.text, crate::i18n::fl!("chat-long-form-cut"));
    let short = view.read_with(cx, |view, _| {
        let pane = view.chats.panes().next().unwrap();
        pane.long_form.preview("just this")
    });
    assert_eq!(short.len(), 1);
}

#[gpui::test]
fn preview_keeps_escape_and_the_send_key(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    cx.simulate_input("draft");
    click("chat-long-form-preview", cx);
    poll(&view, &program, cx);
    // Typing or pasting in Preview never edits the hidden draft, and Enter
    // adds nothing.
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted".into()));
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-shift-v"
    });
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    assert_eq!(composer_text(&view, cx), "draft");
    // The chat takes the paste, so the terminal beneath never sees it.
    let pane = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    assert!(cx.update(|window, cx| view.update(cx, |view, cx| view.chat_paste(&pane, window, cx))));
    cx.simulate_keystrokes("escape");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-write").is_none());
    assert_eq!(composer_text(&view, cx), "draft");

    click("chat-long-form", cx);
    poll(&view, &program, cx);
    click("chat-long-form-preview", cx);
    poll(&view, &program, cx);
    cx.simulate_keystrokes(send_key());
    assert_eq!(prompt_text(&mut stream), "draft");
}

#[gpui::test]
fn suggestions_keeps_enter_for_newlines_and_opens_on_send(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    poll(&view, &program, cx);
    click("chat-long-form", cx);
    poll(&view, &program, cx);
    cx.simulate_input("/suggestions");
    cx.simulate_keystrokes("enter");
    assert_eq!(composer_text(&view, cx), "/suggestions\n");
    cx.simulate_keystrokes(send_key());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-long-form-editor").is_none());
    assert!(cx.debug_bounds("chat-suggestions-popover").is_some());
    assert_eq!(composer_text(&view, cx), "");
}
