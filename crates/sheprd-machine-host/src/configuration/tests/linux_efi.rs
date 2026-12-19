use super::*;
use crate::metadata::{GuestMetadata, GuestOs, MachineCapabilities, write_in};

#[test]
fn linux_efi_bundle_reads_efi_vars_ignores_state_and_skips_macos_guide() {
    let root = tempfile::tempdir().expect("tempdir");
    let folder = root.path().join("linux-dev");
    fs::create_dir_all(&folder).expect("dir");
    fs::write(folder.join(DISK), b"raw-disk").expect("disk");
    fs::write(folder.join(EFI_VARS), b"efi-vars").expect("efi");
    fs::write(folder.join(IDENTITY), b"generic-id").expect("id");
    // Even if stale state or macOS guide files exist, Linux ignores them.
    fs::write(folder.join(store::STATE), b"stale").expect("state");
    fs::write(folder.join(GUIDE), b"").expect("guide");
    write_in(&folder, &GuestMetadata::linux_apple_efi(None, true)).expect("metadata");

    let bundle = Bundle::read_in(&folder, true).expect("bundle");
    assert_eq!(bundle.guest.os, GuestOs::Linux);
    assert_eq!(bundle.capabilities(), MachineCapabilities::linux_apple());
    assert_eq!(bundle.saved, None);
    assert_eq!(bundle.guide, None);
    assert!(matches!(
        bundle.boot,
        BootFiles::LinuxEfi {
            seed_iso: None,
            serial_log: Some(_),
            ..
        }
    ));

    // When `seed.iso` is present, it is attached read-only.
    fs::write(folder.join(SEED_ISO), b"cidata").expect("seed");
    let with_seed = Bundle::read_in(&folder, true).expect("bundle with seed");
    assert!(matches!(
        with_seed.boot,
        BootFiles::LinuxEfi {
            seed_iso: Some(_),
            serial_log: Some(_),
            ..
        }
    ));
}

#[test]
fn linux_efi_bundle_requires_efi_variable_store() {
    let root = tempfile::tempdir().expect("tempdir");
    let folder = root.path().join("linux-dev");
    fs::create_dir_all(&folder).expect("dir");
    fs::write(folder.join(DISK), b"raw-disk").expect("disk");
    fs::write(folder.join(IDENTITY), b"generic-id").expect("id");
    write_in(&folder, &GuestMetadata::linux_apple_efi(None, false)).expect("metadata");

    assert!(matches!(
        Bundle::read_in(&folder, false),
        Err(Error::NotInstalled(_))
    ));
}

#[cfg(unix)]
#[test]
fn linux_kvm_bundle_rejects_symlinked_artifacts_and_non_iso_install_links() {
    use crate::metadata::GuestArch;
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().expect("tempdir");
    let outside = tempfile::tempdir().expect("outside");
    let secret = outside.path().join("id_rsa");
    fs::write(&secret, b"private-key").expect("secret");
    let valid_iso = outside.path().join("win11.iso");
    fs::write(&valid_iso, b"iso-bytes").expect("iso");

    let make_clean = |name: &str| {
        let folder = root.path().join(name);
        fs::create_dir_all(&folder).expect("dir");
        fs::write(folder.join(DISK), b"raw-disk").expect("disk");
        fs::write(folder.join(EFI_VARS), b"efi-vars").expect("efi");
        fs::write(folder.join(IDENTITY), b"generic-id").expect("id");
        write_in(
            &folder,
            &GuestMetadata::linux_kvm(GuestArch::X86_64, None, true),
        )
        .expect("metadata");
        folder
    };

    // Baseline clean folder loads cleanly.
    let clean = make_clean("clean-vm");
    assert!(Bundle::read_in(&clean, false).is_ok());

    // Symlinked efi-vars.bin, disk.img, seed.iso, or serial.log are rejected.
    for artifact in [EFI_VARS, DISK, SEED_ISO, SERIAL_LOG] {
        let folder = make_clean(&format!("sym-{artifact}"));
        let target = folder.join(artifact);
        let _ = fs::remove_file(&target);
        symlink(&secret, &target).expect("symlink");
        assert!(
            matches!(
                Bundle::read_in(&folder, false),
                Err(Error::InvalidMetadata { .. })
            ),
            "symlinked {artifact} must be rejected"
        );
    }

    // Symlinked install.iso pointing to a non-ISO secret file is rejected.
    let bad_iso_vm = make_clean("bad-iso-vm");
    symlink(&secret, bad_iso_vm.join("install.iso")).expect("bad iso symlink");
    assert!(matches!(
        Bundle::read_in(&bad_iso_vm, false),
        Err(Error::InvalidMetadata { .. })
    ));

    // Symlinked install.iso pointing to a real `.iso` (Windows staging) is allowed.
    let good_iso_vm = make_clean("good-iso-vm");
    symlink(&valid_iso, good_iso_vm.join("install.iso")).expect("good iso symlink");
    let loaded = Bundle::read_in(&good_iso_vm, false).expect("valid iso bundle");
    let BootFiles::Kvm { extra_isos, .. } = loaded.boot else {
        panic!("expected BootFiles::Kvm");
    };
    assert_eq!(extra_isos.len(), 1);
    assert_eq!(
        extra_isos[0],
        fs::canonicalize(&valid_iso).expect("canon iso")
    );

    // Dangling install.iso symlink (after user removes the installer ISO
    // post-install) is treated as absent optional media so the VM still boots.
    let dangling_vm = make_clean("dangling-iso-vm");
    let gone_iso = outside.path().join("removed-installer.iso");
    symlink(&gone_iso, dangling_vm.join("install.iso")).expect("dangling iso symlink");
    let loaded_dangling = Bundle::read_in(&dangling_vm, false).expect("dangling iso allowed");
    let BootFiles::Kvm { extra_isos, .. } = loaded_dangling.boot else {
        panic!("expected BootFiles::Kvm");
    };
    assert!(extra_isos.is_empty());
}
