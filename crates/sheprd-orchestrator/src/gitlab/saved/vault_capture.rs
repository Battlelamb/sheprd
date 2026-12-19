//! The saved GitLab record is the entry the vault's auto-capture binds: a
//! pasted token replicates, a connected OAuth account makes the whole record
//! a brokered lease, and forgetting every host clears it. Discovery uses the
//! same bindings as a registered sink, without the process-wide registration.
#![allow(clippy::unwrap_used)]
use super::{Kept, OAuth, save_in, save_kept_in};
use secrecy::SecretString;
use sheprd_credentials::{
    Store,
    vault::auto_capture::{CapturePolicy, CredentialClass, discover_existing_credentials},
};
use std::{os::unix::fs::PermissionsExt as _, path::Path};

const NAME: &str = "SHEPRD_GITLAB_CREDENTIALS";

fn captured(dir: &Path) -> Option<CapturePolicy> {
    discover_existing_credentials(dir, "desktop", |_| Store::File)
        .unwrap()
        .into_iter()
        .find(|policy| policy.name == NAME)
}

#[test]
fn tokens_replicate_oauth_is_brokered_and_forgetting_clears() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path();
    save_in(Store::File, path, "gitlab.com", Some("glpat-static".into())).unwrap();
    let policy = captured(path).unwrap();
    assert_eq!(policy.feature, "gitlab");
    assert_eq!(policy.class, CredentialClass::StaticSecret);

    let oauth = Kept::OAuth(OAuth {
        access: SecretString::from("access"),
        refresh: SecretString::from("refresh"),
        expires_at: 1_000,
        application: "app-id".into(),
    });
    save_kept_in(Store::File, path, "gitlab.example.com", Some(oauth)).unwrap();
    assert_eq!(
        captured(path).unwrap().class,
        CredentialClass::RotatingOAuth {
            refresh_owner: "desktop".into(),
        }
    );

    save_in(Store::File, path, "gitlab.example.com", None).unwrap();
    assert_eq!(captured(path).unwrap().class, CredentialClass::StaticSecret);
    save_in(Store::File, path, "gitlab.com", None).unwrap();
    assert!(captured(path).is_none());
}
