use super::*;

#[gpui::test]
fn every_shortcut_is_listed_under_the_tools_even_unused(cx: &mut TestAppContext) {
    hold_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    let heading = cx.debug_bounds("chat-shortcuts-heading").unwrap();
    assert!(cx.debug_bounds("chat-attach-files").unwrap().bottom() <= heading.top());
    assert!(heading.bottom() <= cx.debug_bounds("chat-shortcut-0").unwrap().top());
    assert!(cx.debug_bounds("chat-shortcut-1").is_some());
    assert!(cx.debug_bounds("chat-shortcut-2").is_none());
    // Recent slash commands no longer take root rows.
    cx.simulate_keystrokes("escape");
    cx.simulate_input("/rev");
    poll(&view, &program, cx);
    cx.simulate_keystrokes("tab");
    assert_eq!(draft(&view, cx), "/review ");
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-shortcut-2").is_none());
}

#[gpui::test]
fn keyboard_stacks_root_shortcuts_and_keeps_root_focus(cx: &mut TestAppContext) {
    hold_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    // End selects Edit Shortcuts; Up lands on the last shortcut.
    cx.simulate_keystrokes("end up");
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
fn root_shortcuts_can_be_stacked_without_reordering(cx: &mut TestAppContext) {
    hold_shortcuts(cx);
    cx.update(|cx| Store::record_uses(cx, &["a".into(), "a".into(), "b".into()]));
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands(), cx);
    click(cx, "chat-attach");
    poll(&view, &program, cx);
    click_with(cx, "chat-shortcut-1", crate::keymap::secondary_key());
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "Explain what you changed\n");
    assert!(cx.debug_bounds("chat-shortcut-staged-1").is_some());
    click(cx, "chat-shortcut-0");
    poll(&view, &program, cx);
    assert_eq!(
        draft(&view, cx),
        "Explain what you changed\nPlease continue"
    );
    assert!(cx.debug_bounds("chat-shortcuts-popover").is_none());
}
