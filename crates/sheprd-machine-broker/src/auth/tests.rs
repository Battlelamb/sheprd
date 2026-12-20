#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::TokenStore;
use sheprd_machine_broker_client::protocol::OwnerKind;
use std::fs;
use tempfile::TempDir;

#[test]
fn create_verify_and_revoke_tokens_without_storing_plaintext() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("tokens.json");
    let store = TokenStore::new(&path);

    let (summary, raw) = store.create("Claude Desktop", OwnerKind::Agent).unwrap();
    assert!(raw.starts_with("shvm_"));
    assert_eq!(summary.label, "Claude Desktop");
    assert!(!summary.revoked);

    // Raw token must never appear on disk.
    let on_disk = fs::read_to_string(&path).unwrap();
    assert!(!on_disk.contains(&raw));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let verified = store.verify(&raw).unwrap().expect("valid token");
    assert_eq!(verified.id, summary.id);
    assert!(store.verify("shvm_wrong").unwrap().is_none());
    assert!(store.is_active(&summary.id).unwrap());

    assert!(store.revoke(&summary.id).unwrap());
    assert!(!store.is_active(&summary.id).unwrap());
    assert!(store.verify(&raw).unwrap().is_none());
}

#[test]
fn revoke_all_invalidates_every_active_token() {
    let dir = TempDir::new().unwrap();
    let store = TokenStore::new(dir.path().join("tokens.json"));

    let (_, raw_a) = store.create("Cursor", OwnerKind::Agent).unwrap();
    let (_, raw_b) = store.create("CI Bot", OwnerKind::Automation).unwrap();
    assert_eq!(store.active_count().unwrap(), 2);

    let revoked = store.revoke_all().unwrap();
    assert_eq!(revoked, 2);
    assert_eq!(store.active_count().unwrap(), 0);
    assert!(store.verify(&raw_a).unwrap().is_none());
    assert!(store.verify(&raw_b).unwrap().is_none());
}

#[test]
fn rejects_human_token_kind_and_empty_labels() {
    let dir = TempDir::new().unwrap();
    let store = TokenStore::new(dir.path().join("tokens.json"));

    assert!(store.create("Human", OwnerKind::Human).is_err());
    assert!(store.create("   ", OwnerKind::Agent).is_err());
    assert!(store.create("bad\nlabel", OwnerKind::Agent).is_err());
}
