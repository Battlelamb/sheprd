//! The main sign-in's private file is mirrored into a registered vault sink
//! like its Keychain entry: a PAT replicates, an OAuth pair with a refresh
//! token is a brokered lease, and sign-out or the GitHub CLI clears it.
#![allow(clippy::unwrap_used)]
use super::*;
use sheprd_credentials::vault::{
    CredentialOrigin, MetadataKey, PendingSeal, SyncMode, VaultKey, VaultStore,
    auto_capture::{AutoCaptureSink, register_auto_capture},
};
use std::{os::unix::fs::PermissionsExt as _, path::Path, sync::Arc};

const NAME: &str = "SHEPRD_GITHUB_CREDENTIALS";

struct Registered;

impl Registered {
    fn new(sink: AutoCaptureSink) -> Self {
        register_auto_capture(Some(sink));
        Self
    }
}

impl Drop for Registered {
    fn drop(&mut self) {
        register_auto_capture(None);
    }
}

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn sink(dir: &Path) -> AutoCaptureSink {
    let store = VaultStore::open(&dir.join("vault"), MetadataKey::generate().unwrap()).unwrap();
    store
        .ensure_recipient(&VaultKey::generate().unwrap())
        .unwrap();
    AutoCaptureSink {
        store: Arc::new(store),
        device_id: "desktop".into(),
    }
}

fn captured(sink: &AutoCaptureSink) -> Option<PendingSeal> {
    let mut pending = sink.store.pending().unwrap();
    pending.retain(|seal| seal.name == NAME);
    assert!(pending.len() <= 1);
    pending.pop()
}

#[test]
fn the_main_file_is_the_entry_the_vault_binding_names() {
    assert_eq!(Account::Main.file_name().as_c_str(), MAIN_FILE.file);
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    {
        assert_eq!(MAIN_FILE.service, SERVICE);
        assert_eq!(MAIN_FILE.account, Account::Main.keyring_account());
    }
}

#[test]
fn main_file_sign_ins_are_captured_by_class_and_cleared_on_sign_out() {
    let files = private_dir();
    let vault = private_dir();
    let sink = sink(vault.path());
    let _registered = Registered::new(sink.clone());
    let save = |token: Option<&SecretString>, store| {
        save_file(files.path(), token, store, &Account::Main).unwrap();
    };

    let pat = Credential::new("ghp_static".into(), None, "")
        .unwrap()
        .encode()
        .unwrap();
    save(Some(&pat), Store::File);
    let seal = captured(&sink).unwrap();
    assert_eq!(seal.sync, SyncMode::Replicate);
    assert_eq!(
        seal.origin,
        CredentialOrigin::Sheprd {
            feature: "github".into(),
            account: "github.com".into(),
        }
    );
    assert_eq!(
        seal.scope,
        sheprd_credentials::vault::Scope::only("desktop")
    );

    let oauth = Credential::new("ghu_access".into(), Some("ghr_refresh".into()), "client")
        .unwrap()
        .encode()
        .unwrap();
    save(Some(&oauth), Store::File);
    let seal = captured(&sink).unwrap();
    assert_eq!(
        seal.sync,
        SyncMode::BrokeredLease {
            refresh_owner: "desktop".into(),
        }
    );

    // Sign-out without the opt-in still removes both copies.
    save(None, Store::Environment);
    assert!(
        credentials::read(files.path(), &Account::Main.file_name())
            .unwrap()
            .is_none()
    );
    assert!(captured(&sink).is_none());

    // Choosing the GitHub CLI keeps its marker locally, never in the vault.
    save(Some(&pat), Store::File);
    assert!(captured(&sink).is_some());
    save(Some(&GITHUB_CLI.into()), Store::File);
    assert!(
        credentials::read(files.path(), &Account::Main.file_name())
            .unwrap()
            .is_some()
    );
    assert!(captured(&sink).is_none());
}
