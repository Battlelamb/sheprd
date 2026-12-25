//! A pasted picture is pending until it is saved, so a prompt sent
//! meanwhile waits for it, and it joins only the conversation it was
//! pasted into.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use gpui::TestAppContext;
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

fn picture() -> gpui::Image {
    let bytes = format!("pasted {:?}", std::time::SystemTime::now()).into_bytes();
    gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)
}

fn pane_state(
    view: &gpui::Entity<crate::SheprdWindow>,
    cx: &mut gpui::VisualTestContext,
) -> (usize, Vec<PathBuf>) {
    view.read_with(cx, |view, _| {
        let pane = view.chats.panes().next().unwrap();
        (pane.uploading, pane.attachments.clone())
    })
}

#[gpui::test]
fn a_picture_is_pending_until_it_is_saved(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    let pane = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attach_chat_image(&pane, picture(), window, cx)
        });
    });
    // Before the save lands, a prompt would wait for it.
    let (pending, attached) = pane_state(&view, cx);
    assert_eq!(pending, 1);
    assert!(attached.is_empty());
    cx.run_until_parked();
    poll(&view, &program, cx);
    let (pending, attached) = pane_state(&view, cx);
    assert_eq!(pending, 0);
    let [file] = attached.as_slice() else {
        panic!("one attachment, got {attached:?}");
    };
    std::fs::remove_file(file).unwrap();
}

#[gpui::test]
fn a_picture_never_joins_a_conversation_that_replaced_its_own(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    let pane = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attach_chat_image(&pane, picture(), window, cx)
        });
    });
    // Another program takes the pane while the picture is saved.
    view.update(cx, |view, _| {
        let pane = view.chats.pane_mut(&pane).unwrap();
        pane.target.endpoint = EndpointId::random();
    });
    cx.run_until_parked();
    let (_, attached) = pane_state(&view, cx);
    assert!(attached.is_empty(), "{attached:?}");
}

#[gpui::test]
fn long_pasted_text_attaches_as_a_txt_file(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    let pane = view.read_with(cx, |view, _| {
        view.chats.panes().next().unwrap().target.pane_id.clone()
    });
    let text = format!(
        "{:?}\n{}",
        std::time::SystemTime::now(),
        "log line\n".repeat(40)
    );
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.attach_chat_text(&pane, text.clone(), window, cx)
        });
    });
    cx.run_until_parked();
    poll(&view, &program, cx);
    let (pending, attached) = pane_state(&view, cx);
    assert_eq!(pending, 0);
    let [file] = attached.as_slice() else {
        panic!("one attachment, got {attached:?}");
    };
    assert_eq!(file.extension().unwrap(), "txt");
    assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    std::fs::remove_file(file).unwrap();
}

#[gpui::test]
fn undo_uses_the_paste_time_selection_even_after_more_typing(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    let (pane, input) = view.read_with(cx, |view, _| {
        let pane = view.chats.panes().next().unwrap();
        (pane.target.pane_id.clone(), pane.composer.clone().unwrap())
    });
    let text = format!("log {:?}", std::time::SystemTime::now());
    cx.update(|window, cx| {
        input.update(cx, |field, cx| field.rewrite("a😀b", 1..5, cx));
        view.update(cx, |view, cx| {
            view.attach_chat_text(&pane, text.clone(), window, cx)
        });
        // Edit a different selection before the save callback runs.
        input.update(cx, |field, cx| {
            field.rewrite("a😀b", 5..6, cx);
            field.paste("!", cx);
        });
    });
    cx.run_until_parked();
    poll(&view, &program, cx);
    let (_, attached) = pane_state(&view, cx);
    assert_eq!(attached.len(), 1);
    std::fs::remove_file(&attached[0]).unwrap();
    let [undo, redo] = crate::actions::HISTORY_KEYS;
    let inline = format!("a{text}b");
    for (key, expected, count) in [
        (undo, "a😀b", 1),
        (undo, inline.as_str(), 0),
        (undo, "a😀b", 0),
        (redo, inline.as_str(), 0),
        (redo, "a😀b", 1),
        (redo, "a😀!", 1),
    ] {
        cx.simulate_keystrokes(key);
        assert_eq!(
            input.read_with(cx, |field, _| field.text().to_owned()),
            expected
        );
        assert_eq!(pane_state(&view, cx).1.len(), count);
    }
}
