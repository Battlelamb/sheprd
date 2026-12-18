use super::*;

#[test]
fn receipt_window_refreshes_without_duplicates() {
    let mut accepted = VecDeque::new();
    let first = CommandId::random();
    Journal::remember(&mut accepted, first);
    for _ in 1..HANDLED {
        Journal::remember(&mut accepted, CommandId::random());
    }
    let second = accepted[1];
    Journal::remember(&mut accepted, first);
    Journal::remember(&mut accepted, CommandId::random());
    assert_eq!(accepted.len(), HANDLED);
    assert!(accepted.contains(&first));
    assert!(!accepted.contains(&second));
}

#[test]
fn cli_reports_only_public_turn_metadata() {
    let id = CommandId::random();
    let state = Snapshot {
        version: 1,
        thread: ThreadId::random(),
        active: Some(Saved {
            origin: None,
            row: Queued {
                attachments: vec![sheprd_chat_protocol::Attachment {
                    path: "/private/chat.txt".into(),
                }],
                edit_token: Some(CommandId::random()),
                guest: None,
                held: false,
                id,
                steered: false,
                text: "private".into(),
            },
        }),
        accepted: VecDeque::from([id]),
        waiting: vec![],
    };
    assert_eq!(
        summary(&state),
        [serde_json::json!({
            "id": id, "attachments": 1, "held": false, "dispatch_uncertain": true
        })]
    );
}
