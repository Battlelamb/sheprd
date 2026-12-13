use super::*;
use crate::{teleport::AgentKind, worktree_landing::Landing};

fn prompt(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| {
        let source = view.read(cx).menu.worktree.as_ref().unwrap();
        source.prompt.read(cx).text().to_owned()
    })
}

fn choose(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext, landing: Landing) {
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            // The fixture's host is never looked at, so the picker is set.
            let host = crate::teleport::host_for(&sheprd_client::ConnectTarget::Local).unwrap();
            let mut picker = crate::worktree_landing::Picker::new(host, landing, false);
            picker.prompt = view.menu.landing.take().and_then(|old| old.prompt.clone());
            view.menu.landing = Some(picker);
            cx.notify();
        });
    });
    draw(cx);
}

/// The first prompt is a field of its own beside the name: Shift-Enter
/// breaks its line, its keys never reach the branch or the name, and it is
/// sent only to an agent, not a shell.
#[gpui::test]
fn the_prompt_field_keeps_its_keys(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(760.)));
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
        })
    });
    open_dialog(&view, cx, false, Tab::New);
    choose(&view, cx, Landing::Terminal);
    let proposal = cx.update(|_, cx| view.read(cx).menu.input.as_ref().unwrap().text.clone());

    let field = cx.debug_bounds("worktree-prompt").unwrap();
    cx.simulate_click(field.center(), gpui::Modifiers::none());
    assert!(cx.update(|window, cx| view.read(cx).worktree_prompt_focused(window, cx)));
    cx.simulate_input("Fix the login");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("then test it");
    cx.simulate_keystrokes("backspace");
    assert_eq!(prompt(&view, cx), "Fix the login\nthen test i");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(view.menu.input.as_ref().unwrap().text, proposal);
        assert_eq!(view.worktree_name(cx), None);
    });

    // A shell has nothing to ask, so the prompt waits for an agent, and the
    // dialog says so.
    draw(cx);
    assert!(cx.debug_bounds("worktree-prompt-unasked").is_some());
    assert_eq!(cx.update(|_, cx| view.read(cx).worktree_prompt(cx)), None);
    choose(&view, cx, Landing::Agent(AgentKind::Claude));
    assert!(cx.debug_bounds("worktree-prompt-unasked").is_none());
    assert_eq!(
        cx.update(|_, cx| view.read(cx).worktree_prompt(cx)),
        Some("Fix the login\nthen test i".into())
    );

    // Enter creates from the prompt, carrying it to the agent's landing; the
    // fixture has no daemon, so the dialog stays with its error.
    let field = cx.debug_bounds("worktree-prompt").unwrap();
    cx.simulate_click(field.center(), gpui::Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert_eq!(
            view.menu.page,
            Some(Page::Dialog(WorkspaceAction::NewWorktree))
        );
        assert!(view.menu.error.is_some());
        assert_eq!(
            view.menu.landing.as_ref().unwrap().prompt.as_deref(),
            Some("Fix the login\nthen test i")
        );
    });
    assert_eq!(prompt(&view, cx), "Fix the login\nthen test i");
    // Escape still dismisses from the prompt.
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| assert!(view.read(cx).menu.page.is_none()));
}

#[gpui::test]
fn create_and_send_shortcuts_follow_focus_across_the_form(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(760.)));
    view.update(cx, |view, _| {
        view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
    });
    open_dialog(&view, cx, false, Tab::New);
    choose(&view, cx, Landing::Agent(AgentKind::Claude));
    let field = cx.debug_bounds("worktree-prompt").unwrap();
    cx.simulate_click(field.center(), gpui::Modifiers::none());
    cx.simulate_input("Fix the login");

    cx.update(|window, cx| {
        window.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke: gpui::Keystroke::parse("ctrl-enter").unwrap(),
                is_held: true,
                prefer_character_input: false,
            }),
            cx,
        );
        let landing = view.read(cx).menu.landing.as_ref().unwrap();
        assert!(landing.prompt.is_none());
    });

    // Without a daemon the dialog stays open, so each submission can be
    // checked independently by taking the prompt captured for the agent.
    for selector in ["worktree-prompt", "worktree-name", "dialog-input"] {
        let field = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(field.center(), gpui::Modifiers::none());
        for key in ["cmd-enter", "ctrl-enter"] {
            cx.simulate_keystrokes(key);
            view.update(cx, |view, _| {
                assert!(view.menu.error.take().is_some(), "{selector} {key}");
                assert_eq!(
                    view.menu.landing.as_mut().unwrap().prompt.take().as_deref(),
                    Some("Fix the login"),
                    "{selector} {key}"
                );
            });
        }
    }
    assert_eq!(prompt(&view, cx), "Fix the login");
}

/// The form fits the dialog: nothing in it needs scrolling at the dialog's
/// settled size.
#[gpui::test]
fn the_form_fits_without_scrolling(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(760.)));
    open_dialog(&view, cx, false, Tab::New);
    choose(&view, cx, Landing::Agent(AgentKind::Claude));
    let form = cx.debug_bounds("new-worktree-form").unwrap();
    for part in [
        "worktree-name",
        "worktree-prompt",
        "worktree-where",
        "dialog-input",
    ] {
        let bounds = cx.debug_bounds(part).unwrap();
        assert!(
            bounds.bottom() <= form.bottom() + gpui::px(0.5),
            "{part} ends at {:?}, below the form's {:?}",
            bounds.bottom(),
            form.bottom()
        );
    }
    let _ = view;
}
