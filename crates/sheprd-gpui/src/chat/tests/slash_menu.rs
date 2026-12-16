//! Inline `/` completion popover: category filter tabs and full scrolling.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::{chat::shortcuts::Category, text_shortcuts::Store};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use sheprd_chat_protocol::SlashCommand;
use sheprd_client::ConnectTarget;
use sheprd_remote_control::control::shortcuts::{TextShortcut, TextShortcuts};

fn hold_many_shortcuts(cx: &mut TestAppContext) {
    let shortcuts = (0..6).map(|index| TextShortcut {
        id: format!("s{index}"),
        title: format!("Shortcut {index}"),
        text: format!("Run shortcut {index}"),
        uses: 0,
        pinned: index == 0,
    });
    cx.update(|cx| Store::hold(cx, TextShortcuts::new(shortcuts, 10)));
}

fn with_commands_and_skills() -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Ready.")];
    transcript.commands = [
        ("goal", "Run until finished"),
        ("compact", "Summarize history"),
        ("plan", "Draft a plan"),
        ("review", "Review changes"),
        ("skill:code-audit", "Audit changed files"),
        ("skill:release-notes", "Draft a changelog"),
        ("skill:verify-ui", "Check layout"),
    ]
    .into_iter()
    .map(|(name, description)| SlashCommand {
        name: name.into(),
        description: description.into(),
        hint: None,
    })
    .collect();
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

fn draft(view: &gpui::Entity<crate::SheprdWindow>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |v, cx| {
        v.chats
            .pane("w1:p1")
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
fn slash_popover_shows_filter_tabs_and_all_items_without_see_all(cx: &mut TestAppContext) {
    hold_many_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands_and_skills(), cx);

    cx.simulate_input("/");
    poll(&view, &program, cx);

    assert!(cx.debug_bounds("chat-completions").is_some());
    assert!(cx.debug_bounds("chat-completions-tabs").is_some());
    assert!(cx.debug_bounds("chat-completions-footer").is_some());
    for tab in [
        "chat-completions-tab-all",
        "chat-completions-tab-commands",
        "chat-completions-tab-shortcuts",
        "chat-completions-tab-skills",
    ] {
        assert!(cx.debug_bounds(tab).is_some(), "missing {tab}");
    }
    // Old "See All" links are gone from the inline popover.
    for old_link in ["chat-all-commands", "chat-all-shortcuts", "chat-all-skills"] {
        assert!(cx.debug_bounds(old_link).is_none(), "unexpected {old_link}");
    }
    // More than 2 commands and 2 shortcuts are present without truncation.
    assert!(cx.debug_bounds("chat-completion-3").is_some());
    assert!(cx.debug_bounds("chat-shortcut-completion-5").is_some());
    assert!(cx.debug_bounds("chat-skill-2").is_some());
}

#[gpui::test]
fn slash_filter_tabs_filter_categories_keep_composer_focus_and_reset_on_clear(
    cx: &mut TestAppContext,
) {
    hold_many_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands_and_skills(), cx);

    cx.simulate_input("/");
    poll(&view, &program, cx);

    // Filter to Skills; composer keeps focus so typing still filters immediately.
    click(cx, "chat-completions-tab-skills");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-skill-0").is_some());
    assert!(cx.debug_bounds("chat-skill-2").is_some());
    assert!(cx.debug_bounds("chat-completion-0").is_none());
    assert!(cx.debug_bounds("chat-shortcut-completion-0").is_none());

    // Typing a query that matches only Commands keeps the tab bar open with an empty state,
    // so the person can switch tabs without losing the popover.
    cx.simulate_input("goal");
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "/goal");
    assert!(cx.debug_bounds("chat-completions").is_some());
    assert!(cx.debug_bounds("chat-completions-empty").is_some());
    assert!(cx.debug_bounds("chat-completions-tab-commands").is_some());

    // Switching to Commands reveals /goal and pressing Enter inserts it.
    click(cx, "chat-completions-tab-commands");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completion-0").is_some());
    cx.simulate_keystrokes("enter");
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "/goal ");
    assert!(cx.debug_bounds("chat-completions").is_none());

    // Reopening `/` starts back on All.
    let field = view.read_with(cx, |v, _| {
        v.chats.pane("w1:p1").unwrap().composer.clone().unwrap()
    });
    field.update(cx, |field, cx| field.clear(cx));
    cx.simulate_input("/");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completion-0").is_some());
    assert!(cx.debug_bounds("chat-shortcut-completion-0").is_some());
}

#[gpui::test]
fn slash_escape_dismisses_even_on_an_empty_filtered_tab_and_resets_filter(cx: &mut TestAppContext) {
    hold_many_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands_and_skills(), cx);

    cx.simulate_input("/");
    poll(&view, &program, cx);
    click(cx, "chat-completions-tab-shortcuts");
    poll(&view, &program, cx);
    cx.simulate_input("goal");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completions-empty").is_some());

    cx.simulate_keystrokes("escape");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completions").is_none());

    // Typing again reopens on All, showing /goal immediately.
    cx.simulate_keystrokes("backspace");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completion-0").is_some());
}

#[gpui::test]
fn slash_empty_filtered_tab_consumes_enter_and_long_form_uses_tab_hints(cx: &mut TestAppContext) {
    hold_many_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, with_commands_and_skills(), cx);

    cx.simulate_input("/");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completion-action-enter").is_some());
    assert!(cx.debug_bounds("chat-completion-action-tab").is_none());

    // Filter to Skills, then type a command-only query so the tab is empty.
    click(cx, "chat-completions-tab-skills");
    poll(&view, &program, cx);
    cx.simulate_input("goal");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completions-empty").is_some());

    // Pressing Enter or Tab while the empty filtered popover is open must not submit `/goal`.
    cx.simulate_keystrokes("enter tab");
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "/goal");
    assert!(cx.debug_bounds("chat-completions").is_some());
    assert!(cx.debug_bounds("chat-completions-empty").is_some());

    // In long form, Enter on an empty filtered tab still inserts a newline, and matching rows
    // advertise Tab instead of Enter.
    click(cx, "chat-long-form");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completions-empty").is_some());
    cx.simulate_keystrokes("enter");
    poll(&view, &program, cx);
    assert_eq!(draft(&view, cx), "/goal\n");

    let field = view.read_with(cx, |v, _| {
        v.chats.pane("w1:p1").unwrap().composer.clone().unwrap()
    });
    field.update(cx, |field, cx| field.clear(cx));
    cx.simulate_input("/");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-completion-action-tab").is_some());
    assert!(cx.debug_bounds("chat-completion-action-enter").is_none());
}

#[gpui::test]
fn slash_keyboard_scrolls_long_filtered_and_all_lists(cx: &mut TestAppContext) {
    check_keyboard_scrolling(cx, crate::chat::Program::Missing);
}

#[gpui::test]
fn slash_keyboard_scrolls_with_resume_available(cx: &mut TestAppContext) {
    check_keyboard_scrolling(cx, crate::chat::Program::Found("sheprd-acp".into()));
}

fn check_keyboard_scrolling(cx: &mut TestAppContext, helper: crate::chat::Program) {
    hold_many_shortcuts(cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    // Pin discovery before the first poll so the runner's PATH cannot change the menu.
    let resume = matches!(helper, crate::chat::Program::Found(_));
    view.update(cx, |view, _| view.chats.program = helper);
    let program = Program::new();
    let mut snapshot = with_commands_and_skills();
    if let ServerMessage::Snapshot { transcript, .. } = &mut snapshot {
        transcript
            .commands
            .extend((0..20).map(|index| SlashCommand {
                name: format!("extra-{index}"),
                hint: None,
                description: format!("Extra command {index}"),
            }));
    }
    let _stream = attach_with(&view, &program, snapshot, cx);

    cx.simulate_input("/");
    poll(&view, &program, cx);

    assert_eq!(cx.debug_bounds("chat-resume-completion").is_some(), resume);
    // Down skips headings. Locate the targets among selectable rows, including local commands.
    let (first_shortcut_index, second_skill_index) = view.read_with(cx, |view, cx| {
        let pane = view.chats.pane("w1:p1").unwrap();
        let list = Store::current(cx);
        let rows = pane.palette_rows(&list.shortcuts, view.can_resume_chat(), cx);
        let first = |category| {
            rows.iter()
                .position(|row| row.category() == category)
                .unwrap()
        };
        (first(Category::Shortcuts), first(Category::Skills) + 1)
    });
    for _ in 0..first_shortcut_index {
        cx.simulate_keystrokes("down");
    }
    poll(&view, &program, cx);
    let rows = cx.debug_bounds("chat-completions-rows").unwrap();
    let first_shortcut = cx.debug_bounds("chat-shortcut-completion-0").unwrap();
    assert!(
        rows.contains(&first_shortcut.center()),
        "All view shortcut row out of view: {rows:?} vs {first_shortcut:?}"
    );

    for _ in first_shortcut_index..second_skill_index {
        cx.simulate_keystrokes("down");
    }
    poll(&view, &program, cx);
    let rows = cx.debug_bounds("chat-completions-rows").unwrap();
    let second_skill = cx.debug_bounds("chat-skill-1").unwrap();
    assert!(
        rows.contains(&second_skill.center()),
        "All view skill row out of view: {rows:?} vs {second_skill:?}"
    );

    // Then verify filtered Commands view scrolling without section headings.
    click(cx, "chat-completions-tab-commands");
    poll(&view, &program, cx);
    for _ in 0..18 {
        cx.simulate_keystrokes("down");
    }
    poll(&view, &program, cx);
    let rows = cx.debug_bounds("chat-completions-rows").unwrap();
    let row = cx.debug_bounds("chat-completion-18").unwrap();
    assert!(
        rows.contains(&row.center()),
        "Filtered view row out of view: {rows:?} vs {row:?}"
    );
}
