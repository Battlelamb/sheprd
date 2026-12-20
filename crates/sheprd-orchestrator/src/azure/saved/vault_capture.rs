//! The saved Azure DevOps record is the entry the vault's auto-capture
//! binds, as a static secret: personal access tokens never rotate.
//! Discovery uses the same bindings as a registered sink, without the
//! process-wide registration.
#![allow(clippy::unwrap_used)]
use super::save_in;
use sheprd_credentials::{
    Store,
    vault::auto_capture::{CapturePolicy, CredentialClass, discover_existing_credentials},
};
use std::{os::unix::fs::PermissionsExt as _, path::Path};

fn captured(dir: &Path) -> Option<CapturePolicy> {
    discover_existing_credentials(dir, "desktop", |_| Store::File)
        .unwrap()
        .into_iter()
        .find(|policy| policy.name == "SHEPRD_AZURE_DEVOPS_CREDENTIALS")
}

#[test]
fn tokens_replicate_and_forgetting_the_last_clears() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path();
    save_in(Store::File, path, "contoso", Some("pat-one".into())).unwrap();
    save_in(Store::File, path, "fabrikam", Some("pat-two".into())).unwrap();
    let policy = captured(path).unwrap();
    assert_eq!(policy.feature, "azure-devops");
    assert_eq!(policy.account, "tokens");
    assert_eq!(policy.class, CredentialClass::StaticSecret);

    save_in(Store::File, path, "contoso", None).unwrap();
    assert!(captured(path).is_some());
    save_in(Store::File, path, "fabrikam", None).unwrap();
    assert!(captured(path).is_none());
}
