use super::*;

#[test]
fn recording_targets_are_explicit_and_strict() -> serde_json::Result<()> {
    let op = DisplayOp::Record {
        action: RecordAction::Start,
        viewer: RecordViewer::Chat {
            pane: Some("core:t1".into()),
            machine: false,
        },
    };
    let json = serde_json::to_value(&op)?;
    assert_eq!(json["op"], "record");
    assert_eq!(op, serde_json::from_value(json)?);
    assert!(
        serde_json::from_str::<DisplayOp>(
            r#"{"op":"record","action":"start","viewer":{"kind":"tab","id":2,"pane":"p"}}"#
        )
        .is_err()
    );
    Ok(())
}
