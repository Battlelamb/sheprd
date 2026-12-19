use super::*;

#[test]
fn starter_config_round_trips_and_validates() {
    let dir = tempfile::tempdir().ok();
    assert!(dir.is_some());
    let Some(dir) = dir else { return };
    let config =
        QemuCustomConfig::starter(GuestArch::X86_64, Some("/tmp/installer.iso".to_owned()));
    assert!(write_in(dir.path(), &config).is_ok());
    let read = read_in(dir.path());
    assert_eq!(read.ok(), Some(config));
}

#[test]
fn rejects_forbidden_flags_and_host_exec() {
    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };
    for bad in [
        vec!["-qmp".to_owned(), "unix:/tmp/x".to_owned()],
        vec!["-vnc".to_owned(), ":0".to_owned()],
        vec!["-chardev".to_owned(), "exec,id=x,path=/bin/sh".to_owned()],
        vec![
            "-netdev".to_owned(),
            "tap,id=n,script=/tmp/pwn.sh".to_owned(),
        ],
        vec!["-nic".to_owned(), "tap,script=/tmp/pwn.sh".to_owned()],
        vec!["-drive".to_owned(), "file=/home/user/.bashrc".to_owned()],
        vec!["-fsdev".to_owned(), "local,id=fs0,path=/".to_owned()],
        vec![
            "-virtfs".to_owned(),
            "local,path=/,mount_tag=host".to_owned(),
        ],
        vec![
            "-device".to_owned(),
            "virtio-9p-pci,fsdev=fs0,mount_tag=host".to_owned(),
        ],
        vec![
            "-device".to_owned(),
            "loader,file=/home/user/.ssh/id_rsa,addr=0x100000".to_owned(),
        ],
        vec![
            "-device".to_owned(),
            "usb-host,hostbus=1,hostaddr=2".to_owned(),
        ],
        vec!["-device".to_owned(), "vfio-pci,host=01:00.0".to_owned()],
        vec!["-smbios".to_owned(), "file=/etc/passwd".to_owned()],
        vec!["-acpitable".to_owned(), "file=/etc/shadow".to_owned()],
        vec!["-acpitable".to_owned(), "data=/etc/shadow".to_owned()],
        vec![
            "-boot".to_owned(),
            "order=cd,splash=/home/user/picture.bmp".to_owned(),
        ],
        vec![
            "-device".to_owned(),
            "virtio-net-pci,romfile=/etc/passwd".to_owned(),
        ],
        vec![
            "-audiodev".to_owned(),
            "wav,id=a,out.path=/home/user/.bashrc".to_owned(),
        ],
        vec![
            "-device".to_owned(),
            "ich9-intel-hda,out.path=/tmp/pwn".to_owned(),
        ],
        vec!["-daemonize".to_owned()],
    ] {
        let mut config = QemuCustomConfig::starter(GuestArch::X86_64, None);
        config.extra_args = bad;
        assert!(config.validate(dir.path()).is_err());
    }

    let mut bad_tcp = QemuCustomConfig::starter(GuestArch::X86_64, None);
    bad_tcp.agent = AgentTransport::Tcp {
        guest_port: 7470,
        auth_token: "short".to_owned(),
    };
    assert!(bad_tcp.validate(dir.path()).is_err());
}

#[test]
fn allows_user_device_and_smbios_extra_args() {
    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };
    let mut config = QemuCustomConfig::starter(GuestArch::X86_64, None);
    config.extra_args = vec![
        "-smbios".to_owned(),
        "type=2".to_owned(),
        "-device".to_owned(),
        "ich9-intel-hda".to_owned(),
    ];
    assert!(config.validate(dir.path()).is_ok());
}

#[test]
fn rejects_writable_absolute_drive_and_parent_traversal() {
    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };

    let mut abs_rw = QemuCustomConfig::starter(GuestArch::X86_64, None);
    abs_rw.drives[0].file = "/tmp/other.img".to_owned();
    assert!(abs_rw.validate(dir.path()).is_err());

    let mut traversal = QemuCustomConfig::starter(GuestArch::X86_64, None);
    traversal.drives[0].file = "../escape.img".to_owned();
    assert!(traversal.validate(dir.path()).is_err());

    // Absolute read-only non-image host files (e.g. SSH keys) are rejected.
    let mut abs_secret_drive = QemuCustomConfig::starter(GuestArch::X86_64, None);
    abs_secret_drive.drives.push(CustomDrive {
        file: "/home/user/.ssh/id_rsa".to_owned(),
        format: DiskFormat::Raw,
        interface: DriveInterface::Virtio,
        media: DriveMedia::Disk,
        readonly: true,
    });
    assert!(abs_secret_drive.validate(dir.path()).is_err());

    let mut abs_secret_cdrom = QemuCustomConfig::starter(GuestArch::X86_64, None);
    abs_secret_cdrom.drives.push(CustomDrive {
        file: "/home/user/.ssh/id_rsa".to_owned(),
        format: DiskFormat::Raw,
        interface: DriveInterface::Sata,
        media: DriveMedia::Cdrom,
        readonly: true,
    });
    assert!(abs_secret_cdrom.validate(dir.path()).is_err());

    let mut abs_secret_fw = QemuCustomConfig::starter(GuestArch::X86_64, None);
    abs_secret_fw.firmware = Some(CustomFirmware {
        code: Some("/home/user/.ssh/id_rsa".to_owned()),
        vars: None,
    });
    assert!(abs_secret_fw.validate(dir.path()).is_err());

    let mut rel_secret_fw = QemuCustomConfig::starter(GuestArch::X86_64, None);
    rel_secret_fw.firmware = Some(CustomFirmware {
        code: Some(".ssh/id_rsa".to_owned()),
        vars: None,
    });
    assert!(rel_secret_fw.validate(dir.path()).is_err());

    let mut valid_fw = QemuCustomConfig::starter(GuestArch::X86_64, None);
    valid_fw.firmware = Some(CustomFirmware {
        code: Some("/usr/share/OVMF/OVMF_CODE_4M.fd".to_owned()),
        vars: None,
    });
    assert!(valid_fw.validate(dir.path()).is_ok());

    let resolved_rel =
        resolve_firmware_code_path(dir.path(), "OVMF_CODE.fd", &dir.path().join(FILE));
    assert_eq!(resolved_rel.ok(), Some(dir.path().join("OVMF_CODE.fd")));

    // `machine_opts` rejects file-loading options while allowing safe hardware flags.
    for bad_opt in [
        "kernel=/home/user/.ssh/id_rsa",
        "initrd=/etc/passwd",
        "dtb=/tmp/evil.dtb",
        "memory-backend=mem0",
        "smm=on,kernel=/etc/passwd",
    ] {
        let mut bad = QemuCustomConfig::starter(GuestArch::X86_64, None);
        bad.machine_opts = vec![bad_opt.to_owned()];
        assert!(bad.validate(dir.path()).is_err(), "{bad_opt}");
    }
    let mut good_opts = QemuCustomConfig::starter(GuestArch::X86_64, None);
    good_opts.machine_opts = vec!["smm=on".to_owned(), "vmport=off".to_owned()];
    assert!(good_opts.validate(dir.path()).is_ok());

    // Symlinked drive and firmware vars escaping the VM folder are rejected.
    let outside = tempfile::tempdir().ok();
    let Some(outside) = outside else { return };
    let secret = outside.path().join("id_rsa");
    assert!(fs::write(&secret, b"secret").is_ok());
    let link_disk = dir.path().join("disk.img");
    assert!(std::os::unix::fs::symlink(&secret, &link_disk).is_ok());
    let symlink_cfg = QemuCustomConfig::starter(GuestArch::X86_64, None);
    assert!(symlink_cfg.validate(dir.path()).is_err());
    let _ = fs::remove_file(&link_disk);

    // Symlinked absolute `.iso` pointing to a non-image secret file is rejected.
    let fake_iso = outside.path().join("fake.iso");
    assert!(std::os::unix::fs::symlink(&secret, &fake_iso).is_ok());
    let fake_iso_cfg = QemuCustomConfig::starter(
        GuestArch::X86_64,
        Some(fake_iso.to_string_lossy().into_owned()),
    );
    assert!(fake_iso_cfg.validate(dir.path()).is_err());

    // Standalone QCOW2 v3 image passes; backing-file and external-data-file QCOW2 headers fail.
    let mut clean_qcow2 = vec![0u8; 104];
    clean_qcow2[0..4].copy_from_slice(b"QFI\xfb");
    clean_qcow2[4..8].copy_from_slice(&3u32.to_be_bytes());
    let qcow2_path = dir.path().join("extra.qcow2");
    assert!(fs::write(&qcow2_path, &clean_qcow2).is_ok());

    let mut qcow2_cfg = QemuCustomConfig::starter(GuestArch::X86_64, None);
    qcow2_cfg.drives.push(CustomDrive {
        file: "extra.qcow2".to_owned(),
        format: DiskFormat::Qcow2,
        interface: DriveInterface::Virtio,
        media: DriveMedia::Disk,
        readonly: false,
    });
    assert!(qcow2_cfg.validate(dir.path()).is_ok());

    // Backing-file offset/size set -> rejected.
    let mut backing_qcow2 = clean_qcow2.clone();
    backing_qcow2[8..16].copy_from_slice(&104u64.to_be_bytes());
    backing_qcow2[16..20].copy_from_slice(&16u32.to_be_bytes());
    assert!(fs::write(&qcow2_path, &backing_qcow2).is_ok());
    assert!(qcow2_cfg.validate(dir.path()).is_err());

    // QCOW2 v3 external-data-file incompatible feature bit (1 << 2) -> rejected.
    let mut ext_data_qcow2 = clean_qcow2;
    ext_data_qcow2[72..80].copy_from_slice(&(1u64 << 2).to_be_bytes());
    assert!(fs::write(&qcow2_path, &ext_data_qcow2).is_ok());
    assert!(qcow2_cfg.validate(dir.path()).is_err());
}

#[test]
fn rejects_qemu_option_injection_in_drive_and_firmware_paths() {
    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };

    // Comma or `=` in a relative drive path cannot inject a second `file=` option.
    for injected in [
        "data.img,file=/home/user/.ssh/id_rsa",
        "data.img,readonly=off,file=/etc/passwd",
        "key=val.img",
        "bad\nline.img",
    ] {
        let mut cfg = QemuCustomConfig::starter(GuestArch::X86_64, None);
        cfg.drives[0].file = injected.to_owned();
        assert!(cfg.validate(dir.path()).is_err(), "{injected}");
    }

    // Comma or `=` in an absolute read-only CD-ROM path is also rejected.
    let abs_injected = QemuCustomConfig::starter(
        GuestArch::X86_64,
        Some("/tmp/a,file=/home/user/.ssh/id_rsa.iso".to_owned()),
    );
    assert!(abs_injected.validate(dir.path()).is_err());

    // Comma or `=` in firmware.vars or firmware.code is rejected.
    let mut bad_vars = QemuCustomConfig::starter(GuestArch::X86_64, None);
    bad_vars.firmware = Some(CustomFirmware {
        code: None,
        vars: Some("efi-vars.bin,file=/home/user/.ssh/id_rsa".to_owned()),
    });
    assert!(bad_vars.validate(dir.path()).is_err());

    let mut bad_code = QemuCustomConfig::starter(GuestArch::X86_64, None);
    bad_code.firmware = Some(CustomFirmware {
        code: Some("/usr/share/OVMF/x,file=/etc/passwd.fd".to_owned()),
        vars: None,
    });
    assert!(bad_code.validate(dir.path()).is_err());
}

#[test]
fn attach_and_eject_iso_updates_qemu_json_and_launch_args_preserving_fields() {
    use crate::{
        Display, Settings,
        backend::kvm::{
            args::{self, RuntimePaths},
            probe::{FirmwarePair, HostCapabilities},
        },
        configuration::{BootFiles, Bundle},
        metadata::GuestMetadata,
    };

    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };
    let folder = dir.path().join("vm");
    assert!(fs::create_dir_all(&folder).is_ok());
    assert!(fs::write(folder.join(store::DISK), b"").is_ok());

    let mut starter = QemuCustomConfig::starter(GuestArch::X86_64, None);
    starter.network = NetworkModel::Vmxnet3;
    starter.tpm = true;
    starter.extra_args = vec!["-smbios".to_owned(), "type=2".to_owned()];
    assert!(write_in(&folder, &starter).is_ok());
    assert_eq!(attached_iso(&starter), None);

    // Reject non-.iso file and missing .iso file without mutating qemu.json.
    let notes = dir.path().join("notes.txt");
    assert!(fs::write(&notes, b"not an iso").is_ok());
    assert!(matches!(
        attach_iso_in(&folder, &notes),
        Err(Error::InvalidMetadata { .. })
    ));
    let missing = dir.path().join("missing.iso");
    assert!(matches!(
        attach_iso_in(&folder, &missing),
        Err(Error::Read { .. })
    ));

    // Attach a real temp .iso file and verify qemu.json + QEMU args.
    let iso_a = dir.path().join("ubuntu-24.04.iso");
    assert!(fs::write(&iso_a, b"iso-a").is_ok());
    let canon_a = fs::canonicalize(&iso_a).ok();
    let Some(canon_a) = canon_a else { return };

    let attached = attach_iso_in(&folder, &iso_a);
    assert!(attached.is_ok());
    let persisted = read_in(&folder).ok();
    let Some(persisted) = persisted else { return };
    assert_eq!(attached_iso(&persisted), canon_a.to_str());
    assert_eq!(persisted.drives.len(), 2);
    assert_eq!(persisted.drives[0].file, store::DISK);
    assert!(!persisted.drives[0].readonly);
    assert_eq!(persisted.network, NetworkModel::Vmxnet3);
    assert!(persisted.tpm);
    assert_eq!(
        persisted.extra_args,
        vec!["-smbios".to_owned(), "type=2".to_owned()]
    );

    let host = HostCapabilities {
        arch: GuestArch::X86_64,
        kvm_readable_writable: true,
        qemu: Some(PathBuf::from("/usr/bin/qemu-system-x86_64")),
        ovmf: Some(FirmwarePair {
            code: PathBuf::from("/usr/share/OVMF/OVMF_CODE_4M.fd"),
            vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS_4M.fd"),
        }),
        ovmf_secboot: None,
        swtpm: Some(PathBuf::from("/usr/bin/swtpm")),
        passt: None,
        vhost_vsock: false,
    };
    let runtime = RuntimePaths {
        dir: dir.path().to_owned(),
        qmp_sock: dir.path().join("qmp.sock"),
        display_sock: dir.path().join("display.sock"),
        agent_sock: dir.path().join("agent.sock"),
        swtpm_sock: dir.path().join("swtpm.sock"),
    };
    let bundle = Bundle {
        guest: GuestMetadata::custom_kvm(GuestArch::X86_64, persisted.agent.clone()),
        boot: BootFiles::Kvm {
            identity: vec![1, 2, 3, 4],
            efi_vars: folder.join(store::EFI_VARS),
            seed_iso: None,
            serial_log: None,
            extra_isos: Vec::new(),
        },
        disk: folder.join(store::DISK),
        settings: Settings {
            cpus: 4,
            memory_gib: 4,
            display: Display::Fixed {
                width: 1280,
                height: 800,
            },
        },
        saved: None,
        guide: None,
    };

    let spec = args::build(&folder, &bundle, &host, &runtime, Some(&persisted));
    assert!(spec.is_ok());
    if let Ok(spec) = spec {
        let joined = spec.args.join(" ");
        let expected_file = format!("file={},readonly=on", canon_a.display());
        assert!(joined.contains(&expected_file), "args: {joined}");
        assert!(joined.contains("ide-cd,drive=drive1"), "args: {joined}");
        assert!(
            joined.contains("virtio-blk-pci,drive=drive0"),
            "args: {joined}"
        );
        assert!(joined.contains("vmxnet3"), "args: {joined}");
    }

    // Attaching a second ISO replaces the existing CD-ROM drive in place.
    let iso_b = dir.path().join("debian-12.iso");
    assert!(fs::write(&iso_b, b"iso-b").is_ok());
    let canon_b = fs::canonicalize(&iso_b).ok();
    let Some(canon_b) = canon_b else { return };
    assert!(attach_iso_in(&folder, &iso_b).is_ok());
    let replaced = read_in(&folder).ok();
    let Some(replaced) = replaced else { return };
    assert_eq!(replaced.drives.len(), 2);
    assert_eq!(attached_iso(&replaced), canon_b.to_str());

    // Eject removes the CD-ROM cleanly without touching disk.img or custom fields.
    assert!(eject_iso_in(&folder).is_ok());
    let ejected = read_in(&folder).ok();
    let Some(ejected) = ejected else { return };
    assert_eq!(attached_iso(&ejected), None);
    assert_eq!(ejected.drives.len(), 1);
    assert_eq!(ejected.drives[0].file, store::DISK);
    assert_eq!(ejected.network, NetworkModel::Vmxnet3);
    assert!(ejected.tpm);
    assert_eq!(
        ejected.extra_args,
        vec!["-smbios".to_owned(), "type=2".to_owned()]
    );

    let spec_after_eject = args::build(&folder, &bundle, &host, &runtime, Some(&ejected));
    assert!(spec_after_eject.is_ok());
    if let Ok(spec) = spec_after_eject {
        let joined = spec.args.join(" ");
        assert!(!joined.contains("ide-cd"), "args: {joined}");
        assert!(!joined.contains("debian-12.iso"), "args: {joined}");
        assert!(
            joined.contains("virtio-blk-pci,drive=drive0"),
            "args: {joined}"
        );
    }
}

#[test]
fn attach_iso_preserves_default_disk_when_drives_list_is_empty() {
    use crate::{
        Display, Settings,
        backend::kvm::{
            args::{self, RuntimePaths},
            probe::{FirmwarePair, HostCapabilities},
        },
        configuration::{BootFiles, Bundle},
        metadata::GuestMetadata,
    };

    let dir = tempfile::tempdir().ok();
    let Some(dir) = dir else { return };
    let folder = dir.path().join("vm-empty-drives");
    assert!(fs::create_dir_all(&folder).is_ok());
    assert!(fs::write(folder.join(store::DISK), b"").is_ok());

    let mut cfg = QemuCustomConfig::starter(GuestArch::X86_64, None);
    cfg.drives.clear();
    assert!(write_in(&folder, &cfg).is_ok());

    let iso = dir.path().join("installer.iso");
    assert!(fs::write(&iso, b"iso").is_ok());
    let canon = fs::canonicalize(&iso).ok();
    let Some(canon) = canon else { return };

    assert!(attach_iso_in(&folder, &iso).is_ok());
    let persisted = read_in(&folder).ok();
    let Some(persisted) = persisted else { return };
    assert_eq!(persisted.drives.len(), 2);
    assert_eq!(persisted.drives[0].file, store::DISK);
    assert_eq!(persisted.drives[0].media, DriveMedia::Disk);
    assert!(!persisted.drives[0].readonly);
    assert_eq!(attached_iso(&persisted), canon.to_str());

    let host = HostCapabilities {
        arch: GuestArch::X86_64,
        kvm_readable_writable: true,
        qemu: Some(PathBuf::from("/usr/bin/qemu-system-x86_64")),
        ovmf: Some(FirmwarePair {
            code: PathBuf::from("/usr/share/OVMF/OVMF_CODE_4M.fd"),
            vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS_4M.fd"),
        }),
        ovmf_secboot: None,
        swtpm: None,
        passt: None,
        vhost_vsock: false,
    };
    let runtime = RuntimePaths {
        dir: dir.path().to_owned(),
        qmp_sock: dir.path().join("qmp.sock"),
        display_sock: dir.path().join("display.sock"),
        agent_sock: dir.path().join("agent.sock"),
        swtpm_sock: dir.path().join("swtpm.sock"),
    };
    let bundle = Bundle {
        guest: GuestMetadata::custom_kvm(GuestArch::X86_64, persisted.agent.clone()),
        boot: BootFiles::Kvm {
            identity: vec![1, 2, 3, 4],
            efi_vars: folder.join(store::EFI_VARS),
            seed_iso: None,
            serial_log: None,
            extra_isos: Vec::new(),
        },
        disk: folder.join(store::DISK),
        settings: Settings {
            cpus: 4,
            memory_gib: 4,
            display: Display::Fixed {
                width: 1280,
                height: 800,
            },
        },
        saved: None,
        guide: None,
    };
    let spec = args::build(&folder, &bundle, &host, &runtime, Some(&persisted));
    assert!(spec.is_ok());
    if let Ok(spec) = spec {
        let joined = spec.args.join(" ");
        assert!(
            joined.contains("virtio-blk-pci,drive=drive0"),
            "args: {joined}"
        );
        assert!(joined.contains("ide-cd,drive=drive1"), "args: {joined}");
        assert!(
            joined.contains(&format!("file={},readonly=on", canon.display())),
            "args: {joined}"
        );
    }
}
