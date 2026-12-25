use super::*;
use crate::actions::{HISTORY_KEYS, Redo, Undo};
use gpui::{Entity, VisualTestContext};

fn draft(view: &Entity<crate::SheprdWindow>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        view.chats
            .panes()
            .next()
            .unwrap()
            .composer
            .as_ref()
            .unwrap()
            .read(cx)
            .text()
            .to_owned()
    })
}

#[gpui::test]
fn undo_restores_the_caret_after_word_deletion_and_groups_typing(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    let [undo, redo] = HISTORY_KEYS;
    cx.simulate_input("one two");
    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "alt-backspace"
    } else {
        "ctrl-backspace"
    });
    assert_eq!(draft(&view, cx), "one ");
    cx.simulate_keystrokes(undo);
    assert_eq!(draft(&view, cx), "one two");
    cx.simulate_keystrokes(undo);
    assert_eq!(draft(&view, cx), "");
    cx.simulate_keystrokes(redo);
    cx.simulate_input("!");
    cx.simulate_keystrokes(redo);
    assert_eq!(draft(&view, cx), "one two!");
}

#[gpui::test]
fn edit_menu_undo_and_redo_restore_a_replaced_selection(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    cx.simulate_input("previous prompt");
    cx.simulate_keystrokes(crate::actions::EDIT_KEYS[3]);
    cx.write_to_clipboard(ClipboardItem::new_string("new prompt".into()));
    cx.simulate_keystrokes(paste_key());
    assert_eq!(draft(&view, cx), "new prompt");
    poll(&view, &program, cx);
    cx.update(|window, cx| {
        assert!(window.is_action_available(&Undo, cx));
        assert!(!window.is_action_available(&Redo, cx));
        window.dispatch_action(Box::new(Undo), cx);
    });
    cx.run_until_parked();
    assert_eq!(draft(&view, cx), "previous prompt");
    view.read_with(cx, |view, cx| {
        let pane = view.chats.panes().next().unwrap();
        let input = pane.composer.as_ref().unwrap().read(cx);
        assert_eq!(input.selection(), 0..input.text().len());
    });
    poll(&view, &program, cx);
    cx.update(|window, cx| window.dispatch_action(Box::new(Redo), cx));
    cx.run_until_parked();
    assert_eq!(draft(&view, cx), "new prompt");
}

#[gpui::test]
fn undo_after_send_recovers_a_draft_and_redo_only_clears_it(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut stream = attach_with(&view, &program, idle(), cx);
    cx.simulate_input("first");
    cx.simulate_keystrokes("enter");
    assert_eq!(prompt_text(&mut stream), "first");
    cx.simulate_keystrokes(HISTORY_KEYS[0]);
    assert_eq!(draft(&view, cx), "first");
    cx.simulate_keystrokes(HISTORY_KEYS[1]);
    assert_eq!(draft(&view, cx), "");
    cx.simulate_input("second");
    cx.simulate_keystrokes("enter");
    assert_eq!(prompt_text(&mut stream), "second");
}

#[gpui::test]
fn recalling_each_queued_prompt_is_one_local_edit(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let mut snapshot = idle();
    let ServerMessage::Snapshot { transcript, .. } = &mut snapshot else {
        unreachable!()
    };
    transcript.status = Status::Working;
    transcript.queued = ["first", "second"]
        .into_iter()
        .map(|text| sheprd_chat_protocol::Queued {
            edit_token: None,
            guest: None,
            attachments: Vec::new(),
            id: sheprd_chat_protocol::CommandId::random(),
            held: false,
            steered: false,
            text: text.into(),
        })
        .collect();
    let _stream = attach_with(&view, &program, snapshot, cx);
    cx.simulate_keystrokes("up up");
    assert_eq!(draft(&view, cx), "first");
    cx.simulate_keystrokes(HISTORY_KEYS[0]);
    assert_eq!(draft(&view, cx), "second");
    cx.simulate_keystrokes(HISTORY_KEYS[0]);
    assert_eq!(draft(&view, cx), "");
}

#[gpui::test]
fn focused_composer_keeps_history_keys_bound_to_daemon_commands(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, idle(), cx);
    cx.simulate_input("keep this");
    view.update(cx, |view, _| {
        let commands = &mut Arc::make_mut(view.live.snapshot.as_mut().unwrap()).commands;
        commands[0].binding_labels = HISTORY_KEYS
            .iter()
            .map(|key| key.replace('-', "+"))
            .collect();
        // The custom command remains reachable outside the composer.
        for key in HISTORY_KEYS {
            let key = crate::keymap::parse_keystroke(key).unwrap();
            assert!(
                view.keymap()
                    .custom_command(&view.live.snapshot.as_ref().unwrap().commands, &key, false)
                    .is_some()
            );
        }
    });
    let [undo, redo] = HISTORY_KEYS;
    cx.simulate_keystrokes(undo);
    assert_eq!(draft(&view, cx), "");
    cx.simulate_keystrokes(redo);
    assert_eq!(draft(&view, cx), "keep this");
}
