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
    let paste = Arc::new("x\r\ny".to_owned());
    history.begin_paste(&edit, &paste);
    history.files_changed(files.clone(), Some((paste, &PathBuf::from("pasted.txt"))));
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
    let paste = Arc::new("x".repeat(MAX_HISTORY_BYTES));
    history.begin_paste(&edit, &paste);
    history.files_changed(Vec::new(), Some((paste, &PathBuf::from("log.txt"))));
    let mut files = vec![PathBuf::from("log.txt")];
    assert!(history.restore(false, &mut edit, &mut files));
    assert_eq!(edit.text, "keep");
    assert!(files.is_empty());
    assert!(!history.available(false));
    assert!(history.restore(true, &mut edit, &mut files));
    assert_eq!(files, [PathBuf::from("log.txt")]);
}

#[test]
fn a_file_arriving_during_composition_is_independent_of_the_committed_text() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let mut files = Vec::new();
    let now = Instant::now();
    history.apply(&mut edit, false, now, |edit| {
        edit.replace(None, "n", true, None, Newlines::Keep)
    });
    history.files_changed(files.clone(), None);
    files.push("upload".into());
    history.apply(&mut edit, false, now, |edit| {
        edit.replace(None, "日", false, None, Newlines::Keep)
    });
    for (redo, expected, count) in [
        (false, "日", 0),
        (false, "", 0),
        (true, "日", 0),
        (true, "日", 1),
    ] {
        assert!(history.restore(redo, &mut edit, &mut files));
        assert_eq!(edit.text, expected);
        assert!(edit.marked.is_none());
        assert_eq!(files.len(), count);
    }
}

#[test]
fn a_conversion_arriving_during_composition_precedes_the_committed_text() {
    for started in [false, true] {
        let mut history = History::default();
        let mut edit = Editing::default();
        let paste = Arc::new("log".to_owned());
        if !started {
            history.begin_paste(&edit, &paste);
        }
        let now = Instant::now();
        history.apply(&mut edit, false, now, |edit| {
            edit.replace(None, "n", true, None, Newlines::Keep)
        });
        if started {
            history.begin_paste(&edit, &paste);
        }
        let mut files = vec![PathBuf::from("log.txt")];
        history.files_changed(Vec::new(), Some((paste, &files[0])));
        history.apply(&mut edit, false, now, |edit| {
            edit.replace(None, "日", false, None, Newlines::Keep)
        });
        for (redo, expected, count) in [
            (false, "", 1),
            (false, "log", 0),
            (false, "", 0),
            (true, "log", 0),
            (true, "", 1),
            (true, "日", 1),
        ] {
            assert!(history.restore(redo, &mut edit, &mut files));
            assert_eq!(edit.text, expected);
            assert!(edit.marked.is_none());
            assert_eq!(files.len(), count);
        }
    }
}

#[test]
fn failed_pastes_do_not_create_an_undo_step_or_clear_redo() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let mut files = Vec::new();
    insert(&mut history, &mut edit, "keep", Instant::now());
    assert!(history.restore(false, &mut edit, &mut files));
    history.begin_paste(&edit, &Arc::new("failed".to_owned()));
    assert!(!history.available(false));
    assert!(history.restore(true, &mut edit, &mut files));
    assert_eq!(edit.text, "keep");
}

#[test]
fn conversions_that_finish_in_reverse_order_undo_in_paste_order() {
    let mut history = History::default();
    let mut edit = Editing::default();
    let first = Arc::new("first".to_owned());
    let second = Arc::new("second".to_owned());
    history.begin_paste(&edit, &first);
    history.begin_paste(&edit, &second);
    let mut files = vec![PathBuf::from("second.txt")];
    history.files_changed(Vec::new(), Some((second, &files[0])));
    history.files_changed(files.clone(), Some((first, Path::new("first.txt"))));
    files.push("first.txt".into());
    for (redo, expected, count) in [
        (false, "second", 1),
        (false, "", 1),
        (false, "first", 0),
        (false, "", 0),
        (true, "first", 0),
        (true, "", 1),
        (true, "second", 1),
        (true, "", 2),
    ] {
        assert!(history.restore(redo, &mut edit, &mut files));
        assert_eq!(edit.text, expected);
        assert_eq!(files.len(), count);
        if count == 1 {
            assert_eq!(files[0], Path::new("first.txt"));
        }
    }
}
