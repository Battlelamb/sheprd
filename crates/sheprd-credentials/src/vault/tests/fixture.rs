//! The shared format v1 vectors the iOS and Android vaults also check.

use crate::vault::{
    Entry, Error, Records, VaultKey, open_value, seal_value, seal_value_with_nonce, validate_name,
    validate_value,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::Value;
use std::path::Path;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/vault/v1.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn key(fixture: &Value) -> VaultKey {
    VaultKey::from_slice(&STANDARD.decode(fixture["key"].as_str().unwrap()).unwrap()).unwrap()
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap()
}

#[test]
fn seal_vectors_match_byte_for_byte() {
    let fixture = fixture();
    let key = key(&fixture);
    let vectors = fixture["seal"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for vector in vectors {
        let (id, name) = (text(vector, "id"), text(vector, "name"));
        let value = SecretString::from(text(vector, "value"));
        let nonce: [u8; 12] = STANDARD
            .decode(text(vector, "nonce"))
            .unwrap()
            .try_into()
            .unwrap();
        let sealed = seal_value_with_nonce(&key, id, name, &value, &nonce).unwrap();
        assert_eq!(sealed, text(vector, "sealed"), "{name}");
        let opened = open_value(&key, id, name, text(vector, "sealed")).unwrap();
        assert_eq!(opened.expose_secret(), text(vector, "value"));
    }
}

#[test]
fn must_fail_vectors_do_not_open() {
    let fixture = fixture();
    let key = key(&fixture);
    let vectors = fixture["must_fail"].as_array().unwrap();
    assert!(!vectors.is_empty());
    for vector in vectors {
        let result = open_value(
            &key,
            text(vector, "id"),
            text(vector, "name"),
            text(vector, "sealed"),
        );
        assert!(
            matches!(result, Err(Error::Open)),
            "{}",
            text(vector, "why")
        );
    }
}

#[test]
fn name_vectors_follow_the_shared_rule() {
    let fixture = fixture();
    for name in fixture["names"]["valid"].as_array().unwrap() {
        assert!(validate_name(name.as_str().unwrap()).is_ok(), "{name}");
    }
    for name in fixture["names"]["invalid"].as_array().unwrap() {
        assert!(
            matches!(
                validate_name(name.as_str().unwrap()),
                Err(Error::InvalidName)
            ),
            "{name}"
        );
    }
}

#[test]
fn value_vectors_follow_the_shared_rule() {
    let fixture = fixture();
    let max = usize::try_from(fixture["values"]["max_bytes"].as_u64().unwrap()).unwrap();
    assert_eq!(max, crate::LIMIT);
    assert!(validate_value(&SecretString::from("x".repeat(max))).is_ok());
    assert!(validate_value(&SecretString::from("x".repeat(max + 1))).is_err());
    for value in fixture["values"]["invalid"].as_array().unwrap() {
        let value = SecretString::from(value.as_str().unwrap());
        assert!(matches!(
            validate_value(&value),
            Err(Error::InvalidValue { .. })
        ));
    }
}

#[test]
fn fresh_seals_differ_and_rename_fails_to_open() {
    let key = VaultKey::generate().unwrap();
    let value = SecretString::from("hunter2");
    let a = seal_value(&key, "id", "NAME", &value).unwrap();
    let b = seal_value(&key, "id", "NAME", &value).unwrap();
    assert_ne!(a, b);
    assert!(open_value(&key, "id", "RENAMED", &a).is_err());
    assert!(open_value(&VaultKey::generate().unwrap(), "id", "NAME", &a).is_err());
}

#[test]
fn phone_records_without_desktop_fields_parse() {
    let json = r#"{"version":1,"entries":[{"id":"a","name":"TOKEN","label":"","note":"",
        "scope":{"any_computer":true,"computers":[],"repositories":[]},
        "default_destination":"env","created":1,"updated":2,"sealed":"AAAA"}]}"#;
    let records: Records = serde_json::from_str(json).unwrap();
    records.validate().unwrap();
    let entry: &Entry = &records.entries[0];
    assert_eq!(entry.origin, crate::vault::CredentialOrigin::User);
    assert_eq!(entry.sync, crate::vault::SyncMode::Replicate);
    assert!(entry.deliveries.is_empty());
    let out = serde_json::to_value(&records).unwrap();
    assert_eq!(out["entries"][0]["scope"]["any_computer"], true);
}

#[test]
fn debug_never_shows_key_bytes() {
    let fixture = fixture();
    let shown = format!("{:?}", key(&fixture));
    assert_eq!(shown, "VaultKey([REDACTED])");
}
