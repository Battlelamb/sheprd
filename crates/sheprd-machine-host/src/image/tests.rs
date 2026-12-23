#![allow(clippy::unwrap_used)]
use super::*;

fn name(text: &str) -> Name {
    Name::try_from(text.to_owned()).unwrap()
}

/// A stopped machine's folder under `root`.
fn machine(root: &Path, text: &str) -> PathBuf {
    let folder = root.join(text);
    fs::create_dir_all(&folder).unwrap();
    for file in [AUXILIARY, DISK, HARDWARE, IDENTITY] {
        fs::write(folder.join(file), file).unwrap();
    }
    fs::write(folder.join(SETTINGS), "{}").unwrap();
    folder
}

#[test]
fn no_folder_lists_no_images() {
    let root = tempfile::tempdir().unwrap();
    assert!(list_in(&root.path().join("none")).unwrap().is_empty());
}

#[test]
fn an_image_keeps_the_machine_but_not_who_it_was() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    fs::write(source.join("booted.json"), "{}").unwrap();
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    let image = images.join("base");
    assert_eq!(fs::read(image.join(DISK)).unwrap(), DISK.as_bytes());
    assert_eq!(
        fs::read(image.join(AUXILIARY)).unwrap(),
        AUXILIARY.as_bytes()
    );
    assert!(image.join(SETTINGS).is_file());
    assert!(!image.join(IDENTITY).exists());
    assert!(!image.join("booted.json").exists());
    let listed = list_in(&images).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, name("base"));
}

#[test]
fn a_suspended_machine_makes_no_image() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    fs::write(source.join(STATE), "memory").unwrap();
    let images = root.path().join("images");
    let error = save_in(&source, &name("work"), &images, &name("base")).unwrap_err();
    assert!(matches!(error, Error::Suspended(machine) if machine == name("work")));
    assert!(!images.join("base").exists());
}

#[test]
fn a_missing_machine_makes_no_image() {
    let root = tempfile::tempdir().unwrap();
    let error = save_in(
        &root.path().join("none"),
        &name("none"),
        &root.path().join("images"),
        &name("base"),
    )
    .unwrap_err();
    assert!(matches!(error, Error::NotInstalled(_)));
}

#[test]
fn an_image_is_not_replaced() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    fs::write(source.join(DISK), "changed").unwrap();
    let error = save_in(&source, &name("work"), &images, &name("base")).unwrap_err();
    assert!(matches!(error, Error::Exists(image) if image == name("base")));
    assert_eq!(
        fs::read(images.join("base").join(DISK)).unwrap(),
        DISK.as_bytes()
    );
}

#[test]
fn a_machine_from_an_image_has_its_own_identity_and_no_state() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    let machines = root.path().join("machines");
    let image = images.join("base");
    create_in(&image, &name("base"), &machines, &name("one"), b"new").unwrap();
    let made = machines.join("one");
    assert_eq!(fs::read(made.join(IDENTITY)).unwrap(), b"new");
    assert_eq!(fs::read(made.join(DISK)).unwrap(), DISK.as_bytes());
    assert!(!made.join(STATE).exists());
    fs::write(made.join(DISK), "changed").unwrap();
    assert_eq!(fs::read(image.join(DISK)).unwrap(), DISK.as_bytes());
}

#[test]
fn a_missing_image_makes_no_machine() {
    let root = tempfile::tempdir().unwrap();
    let machines = root.path().join("machines");
    let error = create_in(
        &root.path().join("none"),
        &name("none"),
        &machines,
        &name("one"),
        b"new",
    )
    .unwrap_err();
    assert!(matches!(error, Error::ImageNotFound(image) if image == name("none")));
    assert!(!machines.exists());
}

#[test]
fn a_failed_clone_leaves_nothing_behind() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    fs::remove_file(source.join(HARDWARE)).unwrap();
    let images = root.path().join("images");
    let error = save_in(&source, &name("work"), &images, &name("base")).unwrap_err();
    assert!(matches!(error, Error::Read { .. }));
    assert_eq!(fs::read_dir(&images).unwrap().count(), 0);
}

#[test]
fn settings_are_optional() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    fs::remove_file(source.join(SETTINGS)).unwrap();
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    assert!(!images.join("base").join(SETTINGS).exists());
}

#[test]
fn unused_counts_past_what_is_taken() {
    let taken = |text: &str| ["base", "base-2"].contains(&text);
    assert_eq!(unused(&name("free"), taken), Some(name("free")));
    assert_eq!(unused(&name("base"), taken), Some(name("base-3")));
}

#[test]
fn unused_stays_a_valid_name() {
    let long = name(&"a".repeat(crate::MAX_NAME_BYTES));
    let found = unused(&long, |text| text == long.as_str()).unwrap();
    assert!(found.as_str().len() <= crate::MAX_NAME_BYTES);
    assert_ne!(found, long);
}

/// A machine made from an image of a set-up machine starts without its
/// guide, and keeps the note for the images saved from it.
#[test]
fn a_ready_image_makes_a_machine_without_a_guide() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    fs::write(source.join(READY), "").unwrap();
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    let image = images.join("base");
    assert!(image.join(READY).is_file());
    let machines = root.path().join("machines");
    create_in(&image, &name("base"), &machines, &name("one"), b"new").unwrap();
    assert!(machines.join("one").join(READY).is_file());
    assert!(!machines.join("one").join(GUIDE).exists());
}

/// An image without the note, as every image saved before it was kept, may
/// be set up or not: its machine's guide waits for the agent to say.
#[test]
fn an_image_without_the_note_makes_a_quiet_guide() {
    let root = tempfile::tempdir().unwrap();
    let source = machine(root.path(), "work");
    let images = root.path().join("images");
    save_in(&source, &name("work"), &images, &name("base")).unwrap();
    let machines = root.path().join("machines");
    create_in(
        &images.join("base"),
        &name("base"),
        &machines,
        &name("one"),
        b"new",
    )
    .unwrap();
    let made = machines.join("one");
    assert_eq!(fs::read(made.join(GUIDE)).unwrap(), FROM_IMAGE);
    assert!(!made.join(READY).exists());
}

#[test]
fn windows_clone_preserves_swtpm_state() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("win");
    fs::create_dir_all(source.join("swtpm")).unwrap();
    fs::write(source.join(DISK), "disk").unwrap();
    fs::write(source.join(EFI_VARS), "vars").unwrap();
    fs::write(source.join("swtpm").join("tpm2-00.permall"), b"tpm-secrets").unwrap();
    let guest = GuestMetadata::windows_kvm(metadata::GuestArch::X86_64, None);
    metadata::write_in(&source, &guest).unwrap();

    let images = root.path().join("images");
    save_in(&source, &name("win"), &images, &name("win-img")).unwrap();
    assert_eq!(
        fs::read(images.join("win-img").join("swtpm").join("tpm2-00.permall")).unwrap(),
        b"tpm-secrets"
    );

    let machines = root.path().join("machines");
    create_in(
        &images.join("win-img"),
        &name("win-img"),
        &machines,
        &name("win-clone"),
        b"new-id",
    )
    .unwrap();
    assert_eq!(
        fs::read(
            machines
                .join("win-clone")
                .join("swtpm")
                .join("tpm2-00.permall")
        )
        .unwrap(),
        b"tpm-secrets"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn custom_kvm_clone_preserves_attached_local_drives_and_firmware_vars() {
    use crate::backend::kvm::custom::{
        CustomDrive, CustomFirmware, DiskFormat, DriveInterface, DriveMedia, QemuCustomConfig,
    };
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("custom");
    fs::create_dir_all(source.join("disks")).unwrap();
    let mut qcow2_bytes = vec![0u8; 104];
    qcow2_bytes[0..4].copy_from_slice(b"QFI\xfb");
    qcow2_bytes[4..8].copy_from_slice(&3u32.to_be_bytes());
    fs::write(source.join(DISK), "main-disk").unwrap();
    fs::write(source.join("disks").join("extra.qcow2"), &qcow2_bytes).unwrap();
    fs::write(source.join("custom-vars.fd"), "custom-nvram").unwrap();
    let guest =
        GuestMetadata::custom_kvm(metadata::GuestArch::X86_64, metadata::AgentTransport::None);
    metadata::write_in(&source, &guest).unwrap();

    let mut profile = QemuCustomConfig {
        firmware: Some(CustomFirmware {
            code: None,
            vars: Some("custom-vars.fd".to_owned()),
        }),
        ..QemuCustomConfig::default()
    };
    profile.drives.push(CustomDrive {
        file: "disks/extra.qcow2".to_owned(),
        format: DiskFormat::Qcow2,
        interface: DriveInterface::Virtio,
        media: DriveMedia::Disk,
        readonly: false,
    });
    crate::backend::kvm::custom::write_in(&source, &profile).unwrap();

    let images = root.path().join("images");
    save_in(&source, &name("custom"), &images, &name("custom-img")).unwrap();
    let img = images.join("custom-img");
    assert_eq!(
        fs::read(img.join("disks").join("extra.qcow2")).unwrap(),
        qcow2_bytes
    );
    assert_eq!(
        fs::read(img.join("custom-vars.fd")).unwrap(),
        b"custom-nvram"
    );
}

mod linux_efi;

#[test]
fn a_rename_never_covers_another() {
    let root = tempfile::tempdir().unwrap();
    machine(root.path(), "work");
    machine(root.path(), "other");
    let taken = store::rename_folder(root.path(), &name("work"), &name("other")).unwrap_err();
    assert!(matches!(taken, Error::Exists(taken) if taken == name("other")));
    store::rename_folder(root.path(), &name("work"), &name("Work")).unwrap();
    store::rename_folder(root.path(), &name("Work"), &name("home")).unwrap();
    assert!(root.path().join("home").join(DISK).is_file());
    let gone = store::rename_folder(root.path(), &name("work"), &name("new")).unwrap_err();
    assert!(matches!(gone, Error::NotInstalled(_)));
}
