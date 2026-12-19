//! Settings > Text Shortcuts: the list ordered most used first, and adding,
//! editing, and deleting a shortcut through the shared store.
use super::*;
use crate::text_shortcuts::Store;
use gpui::{px, size};
use sheprd_remote_control::control::shortcuts::{ShortcutSort, TextShortcut, TextShortcuts};

fn shortcut(id: &str, title: &str, text: &str) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: title.into(),
        text: text.into(),
        uses: 0,
        pinned: false,
    }
}

fn page(cx: &mut TestAppContext) -> (Entity<SettingsWindow>, &mut VisualTestContext) {
    cx.update(|cx| {
        Store::hold(
            cx,
            TextShortcuts::new(
                [
                    TextShortcut {
                        id: "a".into(),
                        title: "Carry on".into(),
                        text: "Please continue".into(),
                        uses: 3,
                        pinned: false,
                    },
                    shortcut("b", "", "Review the diff"),
                ],
                10,
            ),
        );
    });
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update_in(cx, |view, window, cx| {
        view.select_section(Section::TextShortcuts, window, cx);
    });
    cx.simulate_resize(size(px(960.), px(1200.)));
    draw(cx);
    (view, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| crate::sidebar::layout_tests::full_draw(window, cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    cx.simulate_click(point, Default::default());
    cx.run_until_parked();
    draw(cx);
}

fn ids(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        Store::current(cx)
            .shortcuts
            .iter()
            .map(|shortcut| shortcut.id.clone())
            .collect()
    })
}

#[gpui::test]
fn the_page_lists_shortcuts_in_order(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx);
    let first = cx.debug_bounds("text-shortcut-0").unwrap();
    let second = cx.debug_bounds("text-shortcut-1").unwrap();
    assert!(first.bottom() <= second.top());
    assert!(cx.debug_bounds("text-shortcuts-add").is_some());
    assert!(cx.debug_bounds("text-shortcuts-empty").is_none());
}

#[gpui::test]
fn deleting_edits_the_shared_list(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx);
    click(cx, "text-shortcut-delete-0");
    assert_eq!(ids(cx), ["b"]);
    let stamped = cx.update(|_, cx| Store::current(cx).updated_ms);
    assert!(stamped > 10, "an edit here is stamped now");
}

#[gpui::test]
fn pinning_keeps_a_shortcut_at_the_top_and_manual_sort_enables_moving(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx);
    // In MostUsed mode, Up/Down buttons are hidden.
    assert!(cx.debug_bounds("text-shortcut-up-0").is_none());
    assert!(cx.debug_bounds("text-shortcut-down-0").is_none());

    // Pinning the second shortcut (`b`, 0 uses) moves it above `a` (3 uses).
    click(cx, "text-shortcut-pin-1");
    assert_eq!(ids(cx), ["b", "a"]);
    assert!(cx.debug_bounds("text-shortcut-pinned-0").is_some());

    // Switching to Manual sort shows Up/Down buttons; pinned `b` still stays
    // above unpinned `a` and cannot move below it.
    cx.update(|_, cx| Store::set_sort(cx, ShortcutSort::Manual));
    draw(cx);
    assert_eq!(
        cx.update(|_, cx| Store::current(cx).sort),
        ShortcutSort::Manual
    );
    assert!(cx.debug_bounds("text-shortcut-down-0").is_some());
    click(cx, "text-shortcut-down-0");
    assert_eq!(ids(cx), ["b", "a"], "pinned stays above unpinned");

    // Unpinning `b` lets manual reordering move `b` and `a` freely.
    click(cx, "text-shortcut-pin-0");
    assert_eq!(ids(cx), ["b", "a"]);
    click(cx, "text-shortcut-down-0");
    assert_eq!(ids(cx), ["a", "b"]);
}

#[gpui::test]
fn a_new_shortcut_saves_once_it_has_text(cx: &mut TestAppContext) {
    let (view, cx) = page(cx);
    click(cx, "text-shortcuts-add-button");
    assert!(cx.debug_bounds("text-shortcut-form").is_some());
    // The title holds the keyboard first.
    cx.simulate_input("Explain");
    draw(cx);
    // Nothing to send yet: Save does nothing.
    click(cx, "text-shortcut-save");
    assert!(cx.debug_bounds("text-shortcut-form").is_some());
    view.update_in(cx, |view, window, cx| {
        let editing = view.text_shortcuts.editing().unwrap();
        let focus = editing.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_input("Explain what you changed");
    draw(cx);
    click(cx, "text-shortcut-save");
    assert!(cx.debug_bounds("text-shortcut-form").is_none());
    let list = cx.update(|_, cx| Store::current(cx));
    assert_eq!(list.shortcuts.len(), 3);
    assert_eq!(list.shortcuts[2].title, "Explain");
    assert_eq!(list.shortcuts[2].text, "Explain what you changed");
}

#[gpui::test]
fn editing_keeps_the_shortcuts_place(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx);
    click(cx, "text-shortcut-edit-0");
    assert!(cx.debug_bounds("text-shortcut-form").is_some());
    cx.simulate_input(" now");
    draw(cx);
    click(cx, "text-shortcut-save");
    let list = cx.update(|_, cx| Store::current(cx));
    assert_eq!(list.shortcuts[0].id, "a");
    assert_eq!(list.shortcuts[0].text, "Please continue now");
    assert_eq!(list.shortcuts[0].uses, 3);
}

#[gpui::test]
fn a_prompt_past_the_limit_shows_its_length_and_cannot_be_saved(cx: &mut TestAppContext) {
    let (view, cx) = page(cx);
    click(cx, "text-shortcuts-add-button");
    let long = "z".repeat(sheprd_remote_control::control::shortcuts::MAX_TEXT_CHARS + 1);
    view.update_in(cx, |view, window, cx| {
        let editing = view.text_shortcuts.editing().unwrap().clone();
        editing.update(cx, |input, cx| {
            input.replace_text_in_range(None, &long, window, cx);
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("text-shortcut-length").is_some());
    click(cx, "text-shortcut-save");
    assert!(
        cx.debug_bounds("text-shortcut-form").is_some(),
        "nothing is cut unseen: the form stays open"
    );
    let list = cx.update(|_, cx| Store::current(cx));
    assert_eq!(list.shortcuts.len(), 2);
}

#[gpui::test]
fn a_new_shortcut_is_kept_when_another_device_fills_the_list(cx: &mut TestAppContext) {
    let (view, cx) = page(cx);
    click(cx, "text-shortcuts-add-button");
    view.update_in(cx, |view, window, cx| {
        let editing = view.text_shortcuts.editing().unwrap().clone();
        editing.update(cx, |input, cx| {
            input.replace_text_in_range(None, "Carry on", window, cx);
        });
    });
    // A phone fills the list while the form is open.
    let max = sheprd_remote_control::control::shortcuts::MAX_SHORTCUTS;
    cx.update(|_, cx| {
        let full: Vec<_> = (0..max)
            .map(|index| shortcut(&format!("p{index}"), "", "go"))
            .collect();
        Store::set(cx, full);
    });
    draw(cx);
    assert!(cx.debug_bounds("text-shortcut-full").is_some());
    click(cx, "text-shortcut-save");
    assert!(
        cx.debug_bounds("text-shortcut-form").is_some(),
        "the draft stays"
    );
    let list = cx.update(|_, cx| Store::current(cx));
    assert_eq!(list.shortcuts.len(), max);
    assert!(list.shortcuts.iter().all(|own| own.text == "go"));
}

fn page_with_issue_prompt(cx: &mut TestAppContext) -> &mut VisualTestContext {
    use sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID;
    cx.update(|cx| {
        Store::hold(
            cx,
            TextShortcuts::with_sort(
                [
                    shortcut("a", "Carry on", "Please continue"),
                    shortcut(ISSUE_PROMPT_ID, "Issue worktree prompt", "Work on {url}"),
                    shortcut("b", "", "Review the diff"),
                ],
                ShortcutSort::Manual,
                10,
            ),
        );
    });
    let (view, cx) = cx.add_window_view(skill_fixture);
    view.update_in(cx, |view, window, cx| {
        view.select_section(Section::TextShortcuts, window, cx);
    });
    cx.simulate_resize(size(px(960.), px(1200.)));
    draw(cx);
    cx
}

#[gpui::test]
fn the_issue_prompt_is_hidden_and_kept_through_edits(cx: &mut TestAppContext) {
    use sheprd_remote_control::control::shortcuts::ISSUE_PROMPT_ID;
    let cx = page_with_issue_prompt(cx);
    // Two rows, not three: the reserved prompt is not listed.
    assert!(cx.debug_bounds("text-shortcut-1").is_some());
    assert!(cx.debug_bounds("text-shortcut-2").is_none());
    // `b` moves up past the hidden prompt, which stays in the list.
    click(cx, "text-shortcut-up-1");
    assert_eq!(ids(cx), ["b", ISSUE_PROMPT_ID, "a"]);
    click(cx, "text-shortcut-pin-1");
    assert!(ids(cx).iter().any(|id| id == ISSUE_PROMPT_ID));
    click(cx, "text-shortcut-delete-0");
    assert!(ids(cx).iter().any(|id| id == ISSUE_PROMPT_ID));
    click(cx, "text-shortcut-delete-0");
    assert_eq!(ids(cx), [ISSUE_PROMPT_ID]);
    // Only the hidden prompt is left: the page reads as empty.
    assert!(cx.debug_bounds("text-shortcuts-empty").is_some());
}

#[gpui::test]
fn add_defaults_merges_missing_starter_shortcuts_and_hides_when_complete(cx: &mut TestAppContext) {
    let (_view, cx) = page(cx);
    // Missing defaults show the Starter shortcuts row.
    assert!(cx.debug_bounds("text-shortcuts-defaults").is_some());
    click(cx, "text-shortcuts-defaults-button");
    let list = cx.update(|_, cx| Store::current(cx));
    let expected = 2 + sheprd_remote_control::control::shortcuts::default_shortcuts().len();
    assert_eq!(list.shortcuts.len(), expected);
    // Existing shortcuts stay intact with their uses preserved.
    assert!(
        list.shortcuts
            .iter()
            .any(|s| s.id == "a" && s.title == "Carry on" && s.uses == 3)
    );
    assert!(list.shortcuts.iter().any(|s| s.id == "b"));
    assert!(
        list.shortcuts
            .iter()
            .any(|s| s.id == "sheprd-default-review-agent" && s.title == "Review agent")
    );
    // Once all defaults are present, the row hides.
    assert!(cx.debug_bounds("text-shortcuts-defaults").is_none());
}

#[gpui::test]
fn prompt_files_list_and_prefill_a_new_shortcut(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let prompts_dir = dir.path().join("prompts");
    sheprd_client::prompts::ensure_builtins(&prompts_dir).unwrap();
    std::fs::write(prompts_dir.join("perf-audit.md"), "# Performance audit\n").unwrap();
    let files = sheprd_client::prompts::list(&prompts_dir);

    let (view, cx) = page(cx);
    view.update_in(cx, |view, _, cx| {
        view.text_shortcuts.set_prompts(prompts_dir.clone(), files);
        cx.notify();
    });
    draw(cx);
    assert!(cx.debug_bounds("text-shortcuts-prompts-folder").is_some());
    assert!(cx.debug_bounds("text-shortcut-prompt-0").is_some());
    assert!(cx.debug_bounds("text-shortcut-prompt-2").is_some());

    // Clicking "Add shortcut" on the custom perf-audit.md pre-fills the form
    // using the actual prompt directory path rather than hardcoding ~/.config.
    click(cx, "text-shortcut-prompt-add-2");
    assert!(cx.debug_bounds("text-shortcut-form").is_some());
    click(cx, "text-shortcut-save");
    assert!(cx.debug_bounds("text-shortcut-form").is_none());
    let expected = sheprd_client::prompts::shortcut_text_for_in(&prompts_dir, "perf-audit.md");
    let list = cx.update(|_, cx| Store::current(cx));
    assert!(
        list.shortcuts
            .iter()
            .any(|shortcut| { shortcut.title == "Perf audit" && shortcut.text == expected })
    );
}
