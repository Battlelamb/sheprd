//! What Sheprd itself sent to wake the agent: never drawn as the person's
//! words, folded to its news in every layout, and opened to the whole text.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::config::ChatLayoutMode;
use gpui::{Modifiers, TestAppContext};
use sheprd_chat_protocol::Automatic;
use sheprd_client::ConnectTarget;

fn user(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            guest: None,
            text: text.into(),
            files: 0,
            note: None,
        },
    }
}

fn updated() -> ServerMessage {
    updated_with(1)
}

/// The conversation with an update telling of `checks` failures.
fn updated_with(checks: usize) -> ServerMessage {
    let news = "\n- A check failed.".repeat(checks);
    let update = format!(
        "{}\n\nacme/app#7 (https://github.com/acme/app/pull/7):{news}\n\nLook closer with `gh pr checks`.",
        Automatic::PullRequests.header()
    );
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![user(1, "Fix it"), agent(2, "Done."), user(3, &update)];
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

#[gpui::test]
fn an_update_folds_to_its_news_and_opens_in_every_layout(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, updated(), cx);
    for mode in ChatLayoutMode::ALL {
        view.update(cx, |view, cx| {
            view.set_chat_layout_with(*mode, |_| Ok(()), cx)
        });
        poll(&view, &program, cx);
        let header = cx
            .debug_bounds("chat-automatic-3")
            .unwrap_or_else(|| panic!("{mode:?}: folded"));
        assert!(cx.debug_bounds("chat-automatic-1").is_none(), "{mode:?}");
        let expanded = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| {
                view.chats
                    .all_panes()
                    .any(|pane| pane.expanded.contains(&EntryId(3)))
            })
        };
        cx.simulate_click(header.center(), Modifiers::default());
        poll(&view, &program, cx);
        assert!(expanded(cx), "{mode:?}: opens");
        // The open text can scroll its header under the pinned prompt, whose
        // click brings the update back into view and leaves it open.
        let header = cx.debug_bounds("chat-automatic-3").unwrap();
        if cx
            .debug_bounds("chat-pinned")
            .is_some_and(|pinned| pinned.contains(&header.center()))
        {
            cx.simulate_click(header.center(), Modifiers::default());
            poll(&view, &program, cx);
            assert!(expanded(cx), "{mode:?}: the pin only scrolls");
            assert!(cx.debug_bounds("chat-pinned").is_none(), "{mode:?}");
        }
        let header = cx.debug_bounds("chat-automatic-3").unwrap();
        cx.simulate_click(header.center(), Modifiers::default());
        poll(&view, &program, cx);
        assert!(!expanded(cx), "{mode:?}: closes");
    }
}

#[gpui::test]
fn layouts_with_bubbles_keep_the_right_for_the_person(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, updated(), cx);
    for (mode, mine, theirs) in [
        (ChatLayoutMode::Bubbles, "chat-bubble-1", "chat-bubble-3"),
        (
            ChatLayoutMode::IMessage,
            "chat-imessage-1",
            "chat-imessage-3",
        ),
    ] {
        view.update(cx, |view, cx| {
            view.set_chat_layout_with(mode, |_| Ok(()), cx)
        });
        poll(&view, &program, cx);
        let mine = cx.debug_bounds(mine).unwrap();
        let theirs = cx.debug_bounds(theirs).unwrap();
        assert!(theirs.left() < mine.left(), "{mode:?}: across");
        assert!(theirs.right() < mine.right(), "{mode:?}: across");
        assert!(cx.debug_bounds("chat-sender-3").is_some(), "{mode:?}");
        assert!(cx.debug_bounds("chat-delivered").is_none(), "{mode:?}");
    }
}

#[gpui::test]
fn a_long_update_opens_to_its_whole_text_not_a_file_card(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, updated_with(200), cx);
    poll(&view, &program, cx);
    view.read_with(cx, |view, _| {
        let pane = view.chats.all_panes().next().unwrap();
        let body = pane.prepared.body(EntryId(3));
        assert!(matches!(
            body.as_deref(),
            Some(crate::chat::prepared::Body::Message(_))
        ));
    });
}
