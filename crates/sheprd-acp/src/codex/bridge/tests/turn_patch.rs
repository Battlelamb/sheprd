use super::*;

#[test]
fn turn_patch_is_cumulative_bounded_and_scoped_to_the_running_turn() {
    let mut bridge = opened();
    for (id, last) in [(2, "final"), (3, ""), (4, "oversized"), (5, "absent")] {
        prompt(&mut bridge, id);
        if last != "absent" {
            let large = "x".repeat(crate::project::MAX_ENTRY_TEXT + 1);
            for (turn, patch) in [
                ("turn-1", "initial"),
                (
                    "turn-1",
                    if last == "oversized" {
                        large.as_str()
                    } else {
                        last
                    },
                ),
                ("turn-0", "late"),
            ] {
                assert!(
                    notify(
                        &mut bridge,
                        "turn/diff/updated",
                        json!({"threadId": THREAD, "turnId": turn, "diff": patch})
                    )
                    .is_empty()
                );
            }
        }
        let end = notify(
            &mut bridge,
            "turn/completed",
            json!({"threadId": THREAD, "turn": {"id":"turn-1","status":"completed"}}),
        );
        let answer = response(&end[0], id).as_ref().unwrap();
        assert_eq!(answer["sheprdTurnPatch"].as_str(), (id < 4).then_some(last));
        serde_json::from_value::<wire::PromptResponse>(answer.clone()).unwrap();
    }
}
