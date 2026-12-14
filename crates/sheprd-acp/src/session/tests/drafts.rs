use sheprd_chat_protocol::{Draft, EditorId, MAX_PROMPT_SIZE, Rejection};

use super::*;

fn set_draft(harness: &mut Harness, conn: u64, text: &str, editor: EditorId) -> CommandId {
    harness.command(
        conn,
        Command::SetDraft {
            text: text.to_owned(),
            editor,
        },
    )
}

fn rejection(messages: &[ServerMessage], command: CommandId) -> Option<Option<Rejection>> {
    messages.iter().find_map(|message| match message {
        ServerMessage::Ack { id, rejected } if *id == command => Some(*rejected),
        _ => None,
    })
}

#[test]
fn a_draft_typed_in_one_client_reaches_the_others() {
    let mut harness = ready();
    // A program that keeps drafts says so with an empty one.
    assert_eq!(harness.transcript().draft, Some(Draft::default()));
    let desk = harness.subscribe(1, false, None);
    let phone = harness.subscribe(2, false, None);
    drain(&desk);
    drain(&phone);
    let editor = EditorId::random();
    let id = set_draft(&mut harness, 1, "half a thought", editor);
    let expected = Draft {
        text: "half a thought".to_owned(),
        editor,
    };
    assert_eq!(harness.transcript().draft, Some(expected.clone()));
    assert_eq!(rejection(&drain(&desk), id), Some(None));
    assert!(drain(&phone).iter().any(|message| matches!(
        message,
        ServerMessage::Change { change: Change::Draft { draft }, .. } if *draft == expected
    )));
    // The same text again changes nothing.
    set_draft(&mut harness, 1, "half a thought", editor);
    assert!(
        !drain(&phone)
            .iter()
            .any(|message| matches!(message, ServerMessage::Change { .. }))
    );
}

#[test]
fn too_long_a_draft_is_refused() {
    let mut harness = ready();
    let desk = harness.subscribe(1, false, None);
    let id = set_draft(
        &mut harness,
        1,
        &"x".repeat(MAX_PROMPT_SIZE + 1),
        EditorId::random(),
    );
    assert_eq!(
        rejection(&drain(&desk), id),
        Some(Some(Rejection::PromptTooLong))
    );
    assert_eq!(harness.transcript().draft, Some(Draft::default()));
}

#[test]
fn turn_patch_reaches_the_phone_and_a_review_prompt_keeps_the_draft() {
    let mut harness = ready();
    let phone = harness.subscribe(1, false, None);
    let turn = prompt(&mut harness, 1, "Update retries");
    let patch = "--- a/retry.ts\n+++ b/retry.ts\n@@ -1 +1 @@\n-old\n+new\n";
    harness.respond(
        turn,
        json!({"stopReason": "end_turn", "sheprdTurnPatch": patch}),
    );
    let mut mirror = Transcript::default();
    for message in drain(&phone) {
        match message {
            ServerMessage::Snapshot { transcript, .. } => mirror = *transcript,
            ServerMessage::Change { change, .. } => mirror.apply(&change).unwrap(),
            _ => {}
        }
    }
    assert!(mirror.entries.iter().any(|entry| matches!(
        &entry.kind,
        EntryKind::Turn(summary) if summary.patch.as_deref() == Some(patch)
    )));
    let editor = EditorId::random();
    set_draft(&mut harness, 1, "Update the docs too.", editor);
    let review = prompt(
        &mut harness,
        1,
        "retry.ts · Line 1\n    + new\n\nCheck the limit.",
    );
    harness.respond(review, json!({"stopReason": "end_turn"}));
    assert_eq!(
        harness.transcript().draft,
        Some(Draft {
            text: "Update the docs too.".to_owned(),
            editor,
        })
    );
}
