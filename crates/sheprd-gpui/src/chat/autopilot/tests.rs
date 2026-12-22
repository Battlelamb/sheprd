use super::*;

#[test]
fn a_step_is_claimed_once_across_windows() {
    let now = Instant::now();
    assert!(claim("chat-a", "fix", "Fix CI", now));
    assert!(!claim(
        "chat-a",
        "fix",
        "Fix CI",
        now + Duration::from_secs(1)
    ));
    assert!(claim("chat-b", "fix", "Fix CI", now));
    // Any window tells Auto's prompt from the person's.
    assert!(sent_by_auto("chat-a", "Fix CI", now));
    assert!(!sent_by_auto("chat-a", "Fix it please", now));
    assert!(claim("chat-a", "fix", "Fix CI", now + KEEP));
    forget("chat-a");
    assert!(!sent_by_auto("chat-a", "Fix CI", now));
    assert!(claim("chat-a", "fix", "Fix CI", now));
}

#[test]
fn the_newest_prompt_and_whether_its_turn_was_stopped() {
    use sheprd_chat_protocol::{Entry, EntryId, TurnEnd, TurnSummary};
    let turn = |id, end| Entry {
        id: EntryId(id),
        kind: EntryKind::Turn(TurnSummary {
            duration_ms: 0,
            ended_ms: None,
            end,
            patch: None,
            tokens: None,
        }),
    };
    let user = |id, text: &str| Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            text: text.into(),
            files: 0,
            note: None,
            guest: None,
        },
    };
    let mut transcript = Transcript::default();
    assert_eq!(latest(&transcript), (None, false));
    transcript.entries = vec![
        user(1, "Fix CI"),
        turn(2, TurnEnd::Cancelled),
        user(3, "Carry on"),
        turn(4, TurnEnd::Done),
    ];
    assert_eq!(
        latest(&transcript),
        (Some((3, "Carry on".into(), true)), false)
    );
    transcript.entries.push(user(5, "Again"));
    transcript.entries.push(turn(6, TurnEnd::Cancelled));
    assert_eq!(latest(&transcript), (Some((5, "Again".into(), true)), true));
}
