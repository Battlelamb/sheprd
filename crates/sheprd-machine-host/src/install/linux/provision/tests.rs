#![allow(clippy::unwrap_used)]
use super::*;
use std::fs;

#[test]
fn refuses_a_taken_name_before_downloading() {
    let root = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let name = Name::try_from("ubuntu".to_owned()).unwrap();
    fs::create_dir(root.path().join("ubuntu")).unwrap();
    let mut stages = Vec::new();
    let made = provision_in(
        root.path(),
        downloads.path(),
        &name,
        super::super::DEFAULT_IMAGE_ID,
        &Counter::default(),
        |stage| stages.push(stage),
    );
    assert!(matches!(made, Err(crate::Error::Exists(_))));
    assert!(stages.is_empty());
}

#[test]
fn stops_before_downloading_once_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let name = Name::try_from("ubuntu".to_owned()).unwrap();
    let counter = Counter::default();
    counter.cancel.store(true, Ordering::Relaxed);
    let made = provision_in(
        root.path(),
        downloads.path(),
        &name,
        super::super::DEFAULT_IMAGE_ID,
        &counter,
        |_| {},
    );
    assert!(matches!(made, Err(crate::Error::Install(Error::Cancelled))));
    assert!(fs::read_dir(downloads.path()).unwrap().next().is_none());
}

#[test]
fn unknown_images_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let name = Name::try_from("ubuntu".to_owned()).unwrap();
    let made = provision_in(
        root.path(),
        root.path(),
        &name,
        "no-such-image",
        &Counter::default(),
        |_| {},
    );
    assert!(made.is_err());
}

/// A second install, in this process or another, waits for none of the
/// first's files: it is refused before it downloads anything.
#[test]
fn a_second_install_is_refused_while_the_lock_is_held() {
    let root = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let held = lock(downloads.path(), LOCK).unwrap();
    let name = Name::try_from("ubuntu".to_owned()).unwrap();
    let mut stages = Vec::new();
    let made = provision_in(
        root.path(),
        downloads.path(),
        &name,
        super::super::DEFAULT_IMAGE_ID,
        &Counter::default(),
        |stage| stages.push(stage),
    );
    assert!(matches!(
        made,
        Err(crate::Error::Install(Error::AnotherInstall))
    ));
    assert!(stages.is_empty());
    drop(held);
    assert!(lock(downloads.path(), LOCK).is_ok());
}
