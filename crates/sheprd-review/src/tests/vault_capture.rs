//! Saved review sign-ins use the entries the vault's auto-capture binds,
//! with a class that follows the record: an API key replicates, and an OAuth
//! session with a refresh token is only ever a brokered lease. Discovery
//! classifies with the same bindings as a registered sink, without touching
//! the process-wide registration other tests share.
#![allow(clippy::unwrap_used)]
use crate::{GREPTILE_ID, SavedCredential, store::save};
use chrono::Utc;
use secrecy::SecretString;
use sheprd_credentials::{
    Store,
    vault::auto_capture::{CapturePolicy, CredentialClass, discover_existing_credentials},
};
use std::{os::unix::fs::PermissionsExt as _, path::Path};

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn api_key() -> SavedCredential {
    SavedCredential::ApiKey {
        token: SecretString::from("grp_static_key".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    }
}

fn oauth() -> SavedCredential {
    SavedCredential::OAuth {
        access_token: SecretString::from("access".to_owned()),
        refresh_token: Some(SecretString::from("refresh".to_owned())),
        expires_at: Some(Utc::now()),
        client_id: Some("sheprd".into()),
        token_endpoint: None,
        tenant: None,
        email: None,
        api_url: None,
    }
}

fn captured(dir: &Path, name: &str) -> Option<CapturePolicy> {
    discover_existing_credentials(dir, "desktop", |_| Store::File)
        .unwrap()
        .into_iter()
        .find(|policy| policy.name == name)
}

fn lease() -> CredentialClass {
    CredentialClass::RotatingOAuth {
        refresh_owner: "desktop".into(),
    }
}

#[test]
fn greptile_sign_ins_bind_by_class_and_sign_out_clears_them() {
    let dir = private_dir();
    let name = "SHEPRD_GREPTILE_CREDENTIALS";
    save(Store::File, dir.path(), GREPTILE_ID, Some(&api_key())).unwrap();
    let policy = captured(dir.path(), name).unwrap();
    assert_eq!(policy.feature, "greptile");
    assert_eq!(policy.class, CredentialClass::StaticSecret);

    save(Store::File, dir.path(), GREPTILE_ID, Some(&oauth())).unwrap();
    assert_eq!(captured(dir.path(), name).unwrap().class, lease());

    save(Store::File, dir.path(), GREPTILE_ID, None).unwrap();
    assert!(captured(dir.path(), name).is_none());
}

#[test]
fn other_review_services_share_one_entry_brokered_while_any_rotates() {
    let dir = private_dir();
    let name = "SHEPRD_REVIEW_CREDENTIALS";
    save(Store::File, dir.path(), "acme", Some(&api_key())).unwrap();
    let policy = captured(dir.path(), name).unwrap();
    assert_eq!(policy.feature, "reviews");
    assert_eq!(policy.class, CredentialClass::StaticSecret);

    save(Store::File, dir.path(), "other", Some(&oauth())).unwrap();
    assert_eq!(captured(dir.path(), name).unwrap().class, lease());

    save(Store::File, dir.path(), "other", None).unwrap();
    assert_eq!(
        captured(dir.path(), name).unwrap().class,
        CredentialClass::StaticSecret
    );
    save(Store::File, dir.path(), "acme", None).unwrap();
    assert!(captured(dir.path(), name).is_none());
}
