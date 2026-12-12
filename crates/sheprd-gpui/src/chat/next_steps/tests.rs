use super::*;
use sheprd_chat_protocol::Entry;
use sheprd_remote_control::control::shortcuts::TextShortcut;

fn reply(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::Agent { text: text.into() },
    }
}

#[test]
fn history_keeps_the_other_choices_and_marks_the_exact_followup() {
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![
        reply(
            1,
            "~~~\n::next Example\n~~~\n::next Commit\n::next Run it\n::next Again",
        ),
        Entry {
            id: EntryId(2),
            kind: EntryKind::User {
                text: "Commit".into(),
                files: 0,
                note: None,
                guest: None,
            },
        },
        reply(3, "::next Again\n::next Push"),
        reply(4, "Nothing else."),
    ];
    let rows = history(&transcript, &TextShortcuts::default());
    assert_eq!(
        rows.iter()
            .map(|row| (row.chip.label.as_str(), row.sent))
            .collect::<Vec<_>>(),
        [
            ("Again", false),
            ("Push", false),
            ("Commit", true),
            ("Run it", false)
        ]
    );
    assert_eq!(matching(&rows, " RUN ").next(), rows.last());
    assert!(matching(&rows, "example").next().is_none());
}

#[test]
fn history_resolves_available_shortcuts_and_bounds_the_list() {
    let shortcuts = TextShortcuts::new(
        [TextShortcut {
            id: "ship".into(),
            title: "Ship it".into(),
            text: "Commit and push".into(),
            uses: 0,
            pinned: false,
        }],
        1,
    );
    let mut transcript = Transcript::new("Claude");
    transcript.entries = (1..=110)
        .map(|i| reply(i, &format!("::next Step {i}")))
        .collect();
    transcript
        .entries
        .push(reply(111, "::next shortcut:gone\n::next shortcut:ship"));
    let rows = history(&transcript, &shortcuts);
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0].chip.label, "Ship it");
    assert_eq!(rows[0].chip.text, "Commit and push");
    assert_eq!(rows[1].chip.label, "Step 110");
}
