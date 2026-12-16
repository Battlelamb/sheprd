use super::*;

#[gpui::test]
fn a_slash_command_reappears_above_files_and_home_enter_reuses_it(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-quick-0").is_none());
    cx.simulate_keystrokes("escape");
    cx.simulate_input("/rev");
    poll(&view, &program, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(draft(&view, cx), "/review ");
    let field = view.read_with(cx, |v, _| {
        v.chats.pane("w1:p1").unwrap().composer.clone().unwrap()
    });
    field.update(cx, |field, cx| field.clear(cx));
    cx.simulate_input("this branch");
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    let quick = cx.debug_bounds("chat-quick-0").unwrap();
    assert!(quick.bottom() < cx.debug_bounds("chat-attach-files").unwrap().top());
    cx.simulate_keystrokes("home");
    cx.simulate_keystrokes(stage_enter_keystroke());
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "this branch");
    assert!(cx.debug_bounds("chat-shortcuts-popover").is_some());
    cx.simulate_keystrokes("enter");
    assert_eq!(draft(&view, cx), "/review this branch");
}

#[gpui::test]
fn keyboard_stacks_quick_shortcuts_and_keeps_root_focus(cx: &mut TestAppContext) {
    hold_shortcuts(cx);
    cx.update(|cx| Store::record_uses(cx, &["a".into(), "a".into(), "b".into()]));
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    cx.simulate_keystrokes("home down");
    cx.simulate_keystrokes(stage_enter_keystroke());
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "Explain what you changed\n");
    cx.simulate_keystrokes("up");
    cx.simulate_keystrokes(stage_enter_keystroke());
    poll(&view, &program, cx);
    assert_eq!(
        draft(&view, cx),
        "Explain what you changed\nPlease continue\n"
    );
    assert!(cx.debug_bounds("chat-shortcuts-popover").is_some());
    cx.simulate_keystrokes("escape");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-shortcuts-popover").is_none());
}

#[gpui::test]
fn frequent_shortcuts_can_be_stacked_from_the_root_without_reordering(cx: &mut TestAppContext) {
    hold_shortcuts(cx);
    cx.update(|cx| Store::record_uses(cx, &["a".into(), "a".into(), "b".into()]));
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    click_with(cx, "chat-quick-1", crate::keymap::secondary_key());
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "Explain what you changed\n");
    click(cx, "chat-quick-0");
    poll(&view, &program, cx);
    assert_eq!(
        draft(&view, cx),
        "Explain what you changed\nPlease continue"
    );
    assert!(cx.debug_bounds("chat-shortcuts-popover").is_none());
}
