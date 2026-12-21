#![allow(clippy::unwrap_used)]
use super::*;

#[test]
fn refuses_a_taken_name_before_downloading() {
    let root = tempfile::tempdir().unwrap();
    let downloads = tempfile::tempdir().unwrap();
    let name = Name::try_from("ubuntu".to_owned()).unwrap();
    std::fs::create_dir(root.path().join("ubuntu")).unwrap();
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
    assert!(
        std::fs::read_dir(downloads.path())
            .unwrap()
            .next()
            .is_none()
    );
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
