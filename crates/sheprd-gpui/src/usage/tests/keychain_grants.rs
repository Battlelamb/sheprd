//! The Keychain grants the app keeps across launches.
use super::*;
use crate::usage::access;

#[test]
fn saved_grants_keep_only_known_providers() {
    let granted = access::parse_saved(r#"{"providers":["zed","no-such-provider"]}"#).unwrap();
    assert_eq!(granted.len(), 1);
    assert!(granted.contains(&provider("zed")));
}

#[test]
fn each_app_saves_only_its_own_changes_to_the_latest_grants() {
    use std::{collections::BTreeMap, sync::Mutex};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("usage-keychain.json");
    let read =
        || -> serde_json::Value { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
    std::fs::write(&path, r#"{"providers":["zed","other"]}"#).unwrap();

    // Two apps each took one grant back from the copy they started with.
    let primary = Mutex::new(BTreeMap::from([("zed".to_owned(), false)]));
    let secondary = Mutex::new(BTreeMap::from([("other".to_owned(), false)]));
    access::save_changes(&path, &primary).unwrap();
    access::save_changes(&path, &Mutex::default()).unwrap();
    access::save_changes(&path, &secondary).unwrap();
    assert_eq!(
        read()["providers"],
        serde_json::json!([]),
        "neither denial comes back"
    );

    // The newest change for a provider wins, and a save finds nothing left.
    let pending = Mutex::new(BTreeMap::from([("zed".to_owned(), true)]));
    pending.lock().unwrap().insert("zed".to_owned(), false);
    access::save_changes(&path, &pending).unwrap();
    assert_eq!(read()["providers"], serde_json::json!([]));
    assert!(pending.lock().unwrap().is_empty());

    std::fs::write(&path, b"broken").unwrap();
    let pending = Mutex::new(BTreeMap::from([("zed".to_owned(), true)]));
    access::save_changes(&path, &pending).unwrap();
    assert_eq!(
        read()["providers"],
        serde_json::json!(["zed"]),
        "a damaged copy grants nothing"
    );
}
