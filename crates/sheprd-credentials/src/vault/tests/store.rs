use crate::vault::{CredentialOrigin, Error, MetadataKey, NewEntry, Scope, VaultKey, VaultStore};
use secrecy::{ExposeSecret as _, SecretString};

fn store(dir: &std::path::Path) -> VaultStore {
    VaultStore::open(&dir.join("vault"), MetadataKey::generate().unwrap()).unwrap()
}

fn named(name: &str) -> NewEntry {
    NewEntry {
        name: name.to_owned(),
        scope: Scope::only("mac"),
        ..NewEntry::default()
    }
}

fn sheprd_origin() -> CredentialOrigin {
    CredentialOrigin::Sheprd {
        feature: "github".to_owned(),
        account: "octo".to_owned(),
    }
}

#[test]
fn put_reveal_remove_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    let first = store
        .put(&key, named("API_KEY"), &SecretString::from("one"), 10)
        .unwrap();
    let second = store
        .put(&key, named("API_KEY"), &SecretString::from("two"), 20)
        .unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!((second.created, second.updated), (10, 20));
    assert_eq!(
        store
            .reveal(&key, "API_KEY")
            .unwrap()
            .unwrap()
            .expose_secret(),
        "two"
    );
    assert_eq!(store.load().unwrap().entries.len(), 1);
    assert!(store.remove("API_KEY").unwrap());
    assert!(!store.remove("API_KEY").unwrap());
    assert!(store.reveal(&key, "API_KEY").unwrap().is_none());
}

#[test]
fn records_file_is_private_and_sealed() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    store
        .put(
            &key,
            named("PLAIN_NAME"),
            &SecretString::from("plain-value"),
            1,
        )
        .unwrap();
    let path = store.dir().join("records.enc");
    let bytes = std::fs::read(&path).unwrap();
    let haystack = String::from_utf8_lossy(&bytes);
    assert!(!haystack.contains("PLAIN_NAME"));
    assert!(!haystack.contains("plain-value"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir = std::fs::metadata(store.dir()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir, 0o700);
    }
}

#[test]
fn listing_needs_only_the_metadata_key() {
    let temp = tempfile::tempdir().unwrap();
    let metadata = MetadataKey::generate().unwrap();
    let dir = temp.path().join("vault");
    let store = VaultStore::open(&dir, metadata.clone()).unwrap();
    store
        .put(
            &VaultKey::generate().unwrap(),
            named("LISTED"),
            &SecretString::from("v"),
            1,
        )
        .unwrap();
    let reopened = VaultStore::open(&dir, metadata).unwrap();
    assert!(reopened.find("LISTED").unwrap().is_some());
    let wrong = VaultStore::open(&dir, MetadataKey::generate().unwrap()).unwrap();
    assert!(matches!(wrong.load(), Err(Error::Open)));
}

#[cfg(unix)]
#[test]
fn refuses_a_symlinked_or_shared_records_file() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    store
        .put(&key, named("A"), &SecretString::from("v"), 1)
        .unwrap();
    let path = store.dir().join("records.enc");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(store.load(), Err(Error::Permissions { .. })));
    std::fs::remove_file(&path).unwrap();
    let elsewhere = temp.path().join("elsewhere");
    std::fs::write(&elsewhere, b"x").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    assert!(matches!(store.load(), Err(Error::Permissions { .. })));
    assert!(
        store
            .put(&key, named("B"), &SecretString::from("v"), 1)
            .is_err()
    );
}

#[test]
fn rejects_invalid_names_and_values() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    assert!(matches!(
        store.put(&key, named("9BAD"), &SecretString::from("v"), 1),
        Err(Error::InvalidName)
    ));
    assert!(matches!(
        store.put(&key, named("OK"), &SecretString::from("  "), 1),
        Err(Error::InvalidValue { .. })
    ));
    let long = NewEntry {
        label: "x".repeat(201),
        ..named("OK")
    };
    assert!(matches!(
        store.put(&key, long, &SecretString::from("v"), 1),
        Err(Error::InvalidLabel { .. })
    ));
}

#[test]
fn pending_needs_a_recipient_then_no_unlock() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let result = store.enqueue_pending(
        "GH_TOKEN",
        &SecretString::from("t"),
        sheprd_origin(),
        Scope::default(),
        1,
    );
    assert!(matches!(result, Err(Error::RecipientMissing)));
    let key = VaultKey::generate().unwrap();
    store.ensure_recipient(&key).unwrap();
    // Locked from here on: only the public half is used.
    store
        .enqueue_pending(
            "GH_TOKEN",
            &SecretString::from("old"),
            sheprd_origin(),
            Scope::default(),
            2,
        )
        .unwrap();
    let seal = store
        .enqueue_pending(
            "GH_TOKEN",
            &SecretString::from("ghp_new"),
            sheprd_origin(),
            Scope::default(),
            3,
        )
        .unwrap();
    let pending = store.pending().unwrap();
    assert_eq!(pending, vec![seal]);
    let raw = std::fs::read(store.dir().join("pending.enc")).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("ghp_new"));

    let absorbed = store.absorb_pending(&key, 5).unwrap();
    assert_eq!(absorbed.added, vec!["GH_TOKEN".to_owned()]);
    assert!(store.pending().unwrap().is_empty());
    assert!(!store.dir().join("pending.enc").exists());
    assert_eq!(
        store
            .reveal(&key, "GH_TOKEN")
            .unwrap()
            .unwrap()
            .expose_secret(),
        "ghp_new"
    );
    assert_eq!(
        store.find("GH_TOKEN").unwrap().unwrap().origin,
        sheprd_origin()
    );

    store
        .enqueue_pending(
            "GH_TOKEN",
            &SecretString::from("rotated"),
            sheprd_origin(),
            Scope::default(),
            6,
        )
        .unwrap();
    let absorbed = store.absorb_pending(&key, 7).unwrap();
    assert_eq!(absorbed.updated, vec!["GH_TOKEN".to_owned()]);
    assert_eq!(
        store
            .reveal(&key, "GH_TOKEN")
            .unwrap()
            .unwrap()
            .expose_secret(),
        "rotated"
    );
}

#[test]
fn pending_never_overwrites_a_users_entry() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    store.ensure_recipient(&key).unwrap();
    store
        .put(&key, named("SHARED"), &SecretString::from("mine"), 1)
        .unwrap();
    store
        .enqueue_pending(
            "SHARED",
            &SecretString::from("sheprd"),
            sheprd_origin(),
            Scope::default(),
            2,
        )
        .unwrap();
    let absorbed = store.absorb_pending(&key, 3).unwrap();
    assert_eq!(absorbed.conflicts, vec!["SHARED".to_owned()]);
    assert_eq!(store.pending().unwrap().len(), 1);
    assert_eq!(
        store
            .reveal(&key, "SHARED")
            .unwrap()
            .unwrap()
            .expose_secret(),
        "mine"
    );
}

#[test]
fn recipient_secret_needs_the_vault_key() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    let made = store.ensure_recipient(&key).unwrap();
    assert_eq!(store.recipient_public().unwrap().unwrap(), made.public());
    assert_eq!(
        store.ensure_recipient(&key).unwrap().public(),
        made.public()
    );
    assert!(
        store
            .recipient_secret(&VaultKey::generate().unwrap())
            .is_err()
    );
}

#[test]
fn adding_never_overwrites_an_entry() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    store
        .add(&key, named("API_KEY"), &SecretString::from("one"), 1)
        .unwrap();
    assert!(matches!(
        store.add(&key, named("API_KEY"), &SecretString::from("two"), 2),
        Err(Error::DuplicateName { name }) if name == "API_KEY"
    ));
    let value = store.reveal(&key, "API_KEY").unwrap().unwrap();
    assert_eq!(value.expose_secret(), "one");
}

#[test]
fn renaming_keeps_the_id_and_never_overwrites_another_entry() {
    let temp = tempfile::tempdir().unwrap();
    let store = store(temp.path());
    let key = VaultKey::generate().unwrap();
    let old = store
        .add(&key, named("OLD"), &SecretString::from("old"), 1)
        .unwrap();
    store
        .add(&key, named("TAKEN"), &SecretString::from("taken"), 1)
        .unwrap();
    assert!(matches!(
        store.rename_and_put(&key, "OLD", named("TAKEN"), &SecretString::from("old"), 2),
        Err(Error::DuplicateName { name }) if name == "TAKEN"
    ));
    let taken = store.reveal(&key, "TAKEN").unwrap().unwrap();
    assert_eq!(taken.expose_secret(), "taken");

    let renamed = store
        .rename_and_put(&key, "OLD", named("NEW"), &SecretString::from("old"), 3)
        .unwrap()
        .unwrap();
    assert_eq!(renamed.id, old.id);
    assert_eq!((renamed.created, renamed.updated), (1, 3));
    let records = store.load().unwrap();
    assert_eq!(records.entries.len(), 2);
    assert!(records.by_name("OLD").is_none());
    let value = store.reveal(&key, "NEW").unwrap().unwrap();
    assert_eq!(value.expose_secret(), "old");
    assert!(
        store
            .rename_and_put(&key, "GONE", named("X"), &SecretString::from("x"), 4)
            .unwrap()
            .is_none()
    );
}
