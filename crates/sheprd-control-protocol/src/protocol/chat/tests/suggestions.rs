use super::*;

#[test]
fn suggestions_target_one_chat_and_return_labels_and_shortcut_ids() {
    let op: ChatOp = serde_json::from_str(r#"{"op":"suggestions"}"#).unwrap();
    assert_eq!(op, ChatOp::Suggestions { pane: None });
    let op = ChatOp::Suggestions {
        pane: Some("core:t7".into()),
    };
    assert_eq!(
        serde_json::to_string(&op).unwrap(),
        r#"{"op":"suggestions","pane":"core:t7"}"#
    );
    let reply = Reply::Suggestions {
        pane_id: "core:t7".into(),
        suggestions: vec![SuggestionInfo {
            label: "Ship it".into(),
            shortcut: Some("ship".into()),
            sent: true,
        }],
    };
    let text = serde_json::to_string(&reply).unwrap();
    assert_eq!(serde_json::from_str::<Reply>(&text).unwrap(), reply);
}
