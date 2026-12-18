#![allow(clippy::unwrap_used)]

use super::View;

#[test]
fn view_deserializes_older_daemon_payload_without_live_routing_fields() {
    let json = r#"{
        "fleet": "a4f2",
        "me": "m1",
        "members": [],
        "hosts": [],
        "removed": 0,
        "pending": 0
    }"#;
    let view: View = serde_json::from_str(json).unwrap();
    assert_eq!(view.anchor, None);
    assert_eq!(view.follow_parent, None);
    assert!(view.followers.is_empty());
    assert!(view.active_relays.is_empty());

    let encoded = serde_json::to_string(&view).unwrap();
    assert!(!encoded.contains("anchor"));
    assert!(!encoded.contains("follow_parent"));
    assert!(!encoded.contains("followers"));
    assert!(!encoded.contains("active_relays"));
}
