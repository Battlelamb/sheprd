use super::*;

fn insert(history: &mut History, edit: &mut Editing, text: &str, now: Instant) {
    history.apply(edit, true, now, |edit| {
        edit.replace(None, text, false, None, Newlines::Keep)
    });
}

#[test]
fn typing_groups_until_a_pause_or_move_and_new_edits_discard_redo() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let mut files = Vec::new();
    let now = Instant::now();
    insert(&mut history, &mut edit, "a", now);
    insert(&mut history, &mut edit, "😀", now);
    let later = now + TYPING_PAUSE;
    insert(&mut history, &mut edit, "b", later);
    edit.select_to(1, false);
    insert(&mut history, &mut edit, "!", later);
    for expected in ["a😀b", "a😀", ""] {
        assert!(history.restore(false, &mut edit, &mut files));
        assert_eq!(edit.text, expected);
    }
    assert!(!history.available(false));
    assert!(history.restore(true, &mut edit, &mut files));
    assert_eq!(edit.text, "a😀");
    insert(&mut history, &mut edit, "c", later);
    assert!(!history.available(true));
    assert!(history.restore(false, &mut edit, &mut files));
    assert_eq!(edit.text, "a😀");
}

#[test]
fn a_composed_character_is_one_step_and_does_not_restore_marked_text() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let now = Instant::now();
    insert(&mut history, &mut edit, "a", now);
    for (text, marking) in [("n", true), ("に", true), ("日", false)] {
        history.apply(&mut edit, false, now, |edit| {
            edit.replace(None, text, marking, None, Newlines::Keep)
        });
    }
    assert!(history.restore(false, &mut edit, &mut Vec::new()));
    assert_eq!(edit.text, "a");
    assert!(edit.marked.is_none());
    assert!(history.restore(true, &mut edit, &mut Vec::new()));
    assert_eq!(edit.text, "a日");
    assert!(edit.marked.is_none());
}

#[test]
fn converting_a_paste_preserves_the_selection_and_other_files_in_both_directions() {
    let mut history = History::default();
    let mut edit = Editing {
        text: "a😀b".into(),
        anchor: 5,
        cursor: 1,
        marked: None,
    };
    let mut files = vec![PathBuf::from("keep")];
    history.converted(&edit, "x\r\ny".into(), files.clone());
    files.push("pasted.txt".into());
    for redo in [false, true] {
        assert!(history.restore(redo, &mut edit, &mut files));
        assert_eq!(edit.text, "ax\nyb");
        assert_eq!(files, [PathBuf::from("keep")]);
        assert!(history.restore(redo, &mut edit, &mut files));
        assert_eq!(edit.text, "a😀b");
        assert_eq!((edit.anchor, edit.cursor), (5, 1));
    }
    assert_eq!(files, [PathBuf::from("keep"), PathBuf::from("pasted.txt")]);
}

#[test]
fn old_snapshots_are_evicted_by_both_size_and_count() {
    let mut history = History::default();
    for _ in 0..=MAX_STEPS {
        history.record(Editing::default(), None);
    }
    assert_eq!(history.undo.steps.len(), MAX_STEPS);
    for _ in 0..2 {
        history.record(
            Editing {
                text: "x".repeat(MAX_HISTORY_BYTES / 2 + 1),
                ..Editing::default()
            },
            None,
        );
    }
    assert_eq!(history.undo.steps.len(), 1);
}

#[test]
fn a_paste_too_large_to_keep_can_still_be_detached_without_losing_the_prompt() {
    let mut history = History::default();
    let mut edit = Editing {
        text: "keep".into(),
        ..Editing::default()
    };
    history.converted(&edit, "x".repeat(MAX_HISTORY_BYTES), Vec::new());
    let mut files = vec![PathBuf::from("log.txt")];
    assert!(history.restore(false, &mut edit, &mut files));
    assert_eq!(edit.text, "keep");
    assert!(files.is_empty());
    assert!(!history.available(false));
    assert!(history.restore(true, &mut edit, &mut files));
    assert_eq!(files, [PathBuf::from("log.txt")]);
}
