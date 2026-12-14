//! A page the agent is still writing: a card counting its lines while the
//! turn runs, the page's card once its fence closes, and its code still if
//! the turn ends before it does.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::chat::{
    prepared::{Body, Part, Prepared},
    session::STREAMING,
};
use gpui::{Modifiers, TestAppContext};
use sheprd_client::ConnectTarget;

const OPEN: &str = "Here:\n```html\n<h1>Deploy</h1>\n<p>12 services</p>\n";

/// The HTML parts of `text` prepared as `key` says: whether each is still
/// being written, and its lines.
fn pages(text: &str, key: u64) -> Vec<(bool, usize)> {
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![agent(1, text)];
    let mut prepared = Prepared::default();
    prepared.update(&transcript, &[(EntryId(1), key)]);
    let Body::Message(parts) = &*prepared.body(EntryId(1)).unwrap() else {
        panic!("not a message");
    };
    parts
        .iter()
        .filter_map(|part| match part {
            Part::Html { code, writing } => Some((*writing, code.source.lines().count())),
            _ => None,
        })
        .collect()
}

#[test]
fn only_a_page_still_being_written_is_a_writing_card() {
    assert_eq!(pages(OPEN, 1 | STREAMING), [(true, 2)]);
    assert_eq!(
        pages(OPEN, 1),
        [],
        "a finished reply's open fence stays code"
    );
    let closed = format!("{OPEN}```\nDone.");
    assert_eq!(pages(&closed, 1 | STREAMING), [(false, 2)]);
    assert_eq!(pages(&closed, 1), [(false, 2)]);
    let code = "Here:\n```rust\nfn main() {}\n";
    assert_eq!(pages(code, 1 | STREAMING), [], "only HTML");
}

#[gpui::test]
fn a_page_shows_a_writing_card_until_its_fence_closes(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Working;
    transcript.entries = vec![agent(1, OPEN)];
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let mut stream = attach_with(&view, &program, snapshot, cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-html-writing-1").is_some());
    assert!(
        cx.debug_bounds("chat-show-page").is_none(),
        "nothing loads yet"
    );

    // Its code, when asked, is what it holds so far.
    let show = cx.debug_bounds("chat-show-code").unwrap();
    cx.simulate_click(show.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-html-code-1").is_some());
    assert!(cx.debug_bounds("chat-html-writing-1").is_none());

    // The fence closes: the page's own card, or its code as asked.
    send(
        &mut stream,
        &change(
            Change::Append {
                id: EntryId(1),
                text: "```\nDone.".into(),
            },
            cursor(1, 1),
        ),
    );
    wait_until(|| {
        poll(&view, &program, cx);
        cx.debug_bounds("chat-html-writing-1").is_none()
    });
    assert!(cx.debug_bounds("chat-html-code-1").is_some());
}

#[gpui::test]
fn a_turn_that_ends_with_the_fence_open_leaves_its_code(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Working;
    transcript.entries = vec![agent(1, OPEN)];
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let mut stream = attach_with(&view, &program, snapshot, cx);
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-html-writing-1").is_some());
    send(
        &mut stream,
        &change(
            Change::Status {
                status: Status::Idle,
            },
            cursor(1, 1),
        ),
    );
    wait_until(|| {
        poll(&view, &program, cx);
        cx.debug_bounds("chat-html-writing-1").is_none()
    });
    assert!(cx.debug_bounds("chat-html-1").is_none(), "no page card");
}

#[gpui::test]
fn an_observed_chat_drops_its_writing_card_when_its_daemon_stops(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.read_only = true;
    transcript.status = Status::Working;
    transcript.entries = vec![agent(1, OPEN)];
    let snapshot = ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    };
    let _stream = attach_with(&view, &program, snapshot, cx);
    // The daemon reports no running agent, so the observed status leaves
    // Working without any transcript message arriving.
    view.update(cx, |view, _| {
        let pane = view.chats.panes_mut().next().unwrap();
        assert!(pane.set_observed_status(Status::Idle));
    });
    poll(&view, &program, cx);
    assert!(
        cx.debug_bounds("chat-html-writing-1").is_none(),
        "the writing card follows the observed status"
    );
}
