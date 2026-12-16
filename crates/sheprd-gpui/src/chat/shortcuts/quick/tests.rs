use super::*;
use sheprd_chat_protocol::SlashCommand;

fn shortcut(id: &str, uses: u64) -> TextShortcut {
    TextShortcut {
        id: id.into(),
        title: String::new(),
        text: id.into(),
        uses,
        pinned: false,
    }
}

#[test]
fn fills_three_places_by_use_count_preserving_ties_and_skipping_unused() {
    let shortcuts = [
        shortcut("a", 1),
        shortcut("b", 2),
        shortcut("c", 2),
        shortcut("d", 3),
        shortcut("e", 0),
    ];
    let rows = shortcuts
        .iter()
        .map(Completion::Shortcut)
        .collect::<Vec<_>>();
    assert_eq!(
        ranked(&[], &rows),
        [rows[3].choice(), rows[1].choice(), rows[2].choice()]
    );
    assert!(ranked(&[], &rows[4..]).is_empty());
}

#[test]
fn recent_choices_move_to_front_without_duplicates_or_unavailable_entries() {
    let a = shortcut("a", 10);
    let b = shortcut("b", 1);
    let skill = SlashCommand {
        name: "skill:audit".into(),
        description: String::new(),
        hint: None,
    };
    let rows = [
        Completion::Shortcut(&a),
        Completion::Shortcut(&b),
        Completion::Command(&skill),
    ];
    let mut recent = Recent::default();
    for row in [rows[1], rows[2], rows[1], Completion::Resume] {
        recent.record(row.choice());
    }
    assert_eq!(
        ranked(&recent.0, &rows),
        [rows[1].choice(), rows[2].choice(), rows[0].choice()]
    );
    assert_eq!(ranked(&recent.0, &rows[..1]), [rows[0].choice()]);
}
