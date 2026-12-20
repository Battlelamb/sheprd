//! Deterministic QEMU command-line construction for Linux, Windows 11, and
//! user-configured Custom QEMU/KVM guests.
//!
//! Pure safe Rust so argument lists and security constraints can be verified
//! by unit tests without spawning QEMU.

use super::{
    custom::{
        CustomDrive, DiskFormat, DisplayDevice, DriveInterface, DriveMedia, InputDevice,
        NetworkModel, QemuCustomConfig, resolve_drive_path, resolve_firmware_code_path,
        resolve_relative_in_folder,
    },
    probe::{FirmwarePair, HostCapabilities},
};
use crate::{
    Display, Error, Result,
    configuration::{
        Bundle, FIT_HEIGHT, FIT_WIDTH, LINUX_DEFAULT_HEIGHT, LINUX_DEFAULT_WIDTH, mac_address,
    },
    metadata::{AgentTransport, BootMetadata, GuestArch, KvmProfile},
};
use std::path::{Path, PathBuf};

/// Runtime Unix socket paths prepared for one running QEMU VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePaths {
    pub dir: PathBuf,
    pub qmp_sock: PathBuf,
    pub display_sock: PathBuf,
    pub agent_sock: PathBuf,
    pub swtpm_sock: PathBuf,
}

/// Complete launch specification produced for `process::spawn`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub qemu_binary: PathBuf,
    pub args: Vec<String>,
    pub needs_swtpm: bool,
    pub swtpm_state_dir: PathBuf,
    pub agent_transport: AgentTransport,
    /// Guest port forwarded from QEMU's kernel-assigned ephemeral loopback
    /// port (`hostfwd=tcp:127.0.0.1:0-:{guest_port}`), queried via QMP once
    /// QEMU starts so no pre-reserved port can be stolen before QEMU binds it.
    pub tcp_agent_guest_port: Option<u16>,
}

/// Builds the QEMU invocation for `bundle` on `host` using `runtime`.
pub fn build(
    folder: &Path,
    bundle: &Bundle,
    host: &HostCapabilities,
    runtime: &RuntimePaths,
    custom: Option<&QemuCustomConfig>,
) -> Result<LaunchSpec> {
    let BootMetadata::LinuxKvm {
        profile,
        serial_console,
        tpm,
        secure_boot,
        ref agent_transport,
    } = bundle.guest.boot
    else {
        return Err(Error::Framework(
            "this machine was created for Apple Virtualization.framework and cannot boot on Linux KVM"
                .to_owned(),
        ));
    };

    if !host.kvm_readable_writable {
        return Err(Error::Framework(host.missing_for_linux().join("; ")));
    }
    let qemu_binary = host
        .qemu
        .clone()
        .ok_or_else(|| Error::Framework(host.missing_for_linux().join("; ")))?;

    let (identity, efi_vars, seed_iso, serial_log, extra_isos) = match &bundle.boot {
        crate::configuration::BootFiles::Kvm {
            identity,
            efi_vars,
            seed_iso,
            serial_log,
            extra_isos,
        } => (identity, efi_vars, seed_iso, serial_log, extra_isos),
        _ => {
            return Err(Error::Framework(
                "missing KVM boot artifacts in machine bundle".to_owned(),
            ));
        }
    };

    let mac = mac_address(identity);
    let (width, height) = display_dimensions(bundle.settings.display, profile);
    let memory_mib = u32::from(bundle.settings.memory_gib).saturating_mul(1024);

    let mut args = vec![
        "-name".to_owned(),
        format!(
            "sheprd-{}",
            folder.file_name().and_then(|n| n.to_str()).unwrap_or("vm")
        ),
        "-nodefaults".to_owned(),
        "-no-user-config".to_owned(),
        "-smp".to_owned(),
        bundle.settings.cpus.to_string(),
        "-m".to_owned(),
        format!("{memory_mib}M"),
    ];

    let effective_tpm;
    let effective_transport;
    let mut tcp_agent_guest_port = None;
    let mut sata_controller_added = false;

    match profile {
        KvmProfile::LinuxDesktop => {
            effective_tpm = tpm;
            effective_transport = agent_transport.clone();
            let ovmf = host
                .ovmf
                .as_ref()
                .ok_or_else(|| Error::Framework(host.missing_for_linux().join("; ")))?;
            push_machine_and_cpu(&mut args, bundle.guest.arch, false);
            push_pflash(&mut args, &ovmf.code, efi_vars);
            push_drive(
                &mut args,
                0,
                &bundle.disk,
                DiskFormat::Raw,
                DriveInterface::Virtio,
                DriveMedia::Disk,
                false,
                bundle.guest.arch,
                &mut sata_controller_added,
            );
            if let Some(seed) = seed_iso {
                push_drive(
                    &mut args,
                    1,
                    seed,
                    DiskFormat::Raw,
                    DriveInterface::Virtio,
                    DriveMedia::Disk,
                    true,
                    bundle.guest.arch,
                    &mut sata_controller_added,
                );
            }
            push_display_device(
                &mut args,
                bundle.guest.arch,
                DisplayDevice::VirtioVga,
                width,
                height,
            );
            push_input_device(&mut args, bundle.guest.arch, InputDevice::UsbTablet);
            push_network(&mut args, NetworkModel::Virtio, &mac, None);
            push_rng(&mut args);
            if serial_console && let Some(log) = serial_log {
                push_serial_log(&mut args, log);
            }
        }
        KvmProfile::Windows => {
            effective_tpm = true;
            effective_transport = agent_transport.clone();
            if !host.can_run_windows() {
                return Err(Error::Framework(host.missing_for_windows().join("; ")));
            }
            let ovmf = host
                .ovmf_secboot
                .as_ref()
                .ok_or_else(|| Error::Framework(host.missing_for_windows().join("; ")))?;
            push_machine_and_cpu(&mut args, bundle.guest.arch, secure_boot);
            push_pflash(&mut args, &ovmf.code, efi_vars);
            // Managed Windows 11 guests always use inbox AHCI (SATA) storage
            // and Intel e1000e networking so boot hardware stays identical
            // whether or not `virtio-win.iso` is attached or the image is
            // cloned. `virtio-win.iso` remains available as a secondary CD-ROM
            // for installing the `vioserial` guest agent driver.
            let disk_iface = DriveInterface::Sata;
            let net_model = NetworkModel::E1000e;
            push_drive(
                &mut args,
                0,
                &bundle.disk,
                DiskFormat::Raw,
                disk_iface,
                DriveMedia::Disk,
                false,
                bundle.guest.arch,
                &mut sata_controller_added,
            );
            let mut next_idx = 1;
            if let Some(seed) = seed_iso {
                push_drive(
                    &mut args,
                    next_idx,
                    seed,
                    DiskFormat::Raw,
                    DriveInterface::Sata,
                    DriveMedia::Cdrom,
                    true,
                    bundle.guest.arch,
                    &mut sata_controller_added,
                );
                next_idx += 1;
            }
            for iso in extra_isos {
                push_drive(
                    &mut args,
                    next_idx,
                    iso,
                    DiskFormat::Raw,
                    DriveInterface::Sata,
                    DriveMedia::Cdrom,
                    true,
                    bundle.guest.arch,
                    &mut sata_controller_added,
                );
                next_idx += 1;
            }
            push_display_device(
                &mut args,
                bundle.guest.arch,
                DisplayDevice::VirtioVga,
                width,
                height,
            );
            push_input_device(&mut args, bundle.guest.arch, InputDevice::UsbTablet);
            push_network(&mut args, net_model, &mac, None);
            push_rng(&mut args);
        }
        KvmProfile::Custom => {
            let custom = custom.ok_or_else(|| {
                Error::Framework("custom VM is missing qemu.json configuration".to_owned())
            })?;
            custom.validate(folder)?;
            effective_tpm = custom.tpm || tpm;
            effective_transport = custom.agent.clone();

            let machine_spec = if custom.machine_opts.is_empty() {
                custom.machine.clone()
            } else {
                format!("{},{}", custom.machine, custom.machine_opts.join(","))
            };
            args.push("-machine".to_owned());
            args.push(machine_spec);
            args.push("-cpu".to_owned());
            args.push(custom.cpu.clone());

            let config_path = folder.join(super::custom::FILE);
            let fw_code = match custom.firmware.as_ref().and_then(|fw| fw.code.as_deref()) {
                Some(code) => Some(resolve_firmware_code_path(folder, code, &config_path)?),
                None => host
                    .ovmf
                    .as_ref()
                    .map(|pair: &FirmwarePair| pair.code.clone()),
            };
            let fw_vars = custom
                .firmware
                .as_ref()
                .and_then(|fw| fw.vars.as_deref())
                .map(|rel| resolve_relative_in_folder(folder, rel, &config_path))
                .transpose()?
                .unwrap_or_else(|| efi_vars.clone());
            if let Some(code) = fw_code {
                push_pflash(&mut args, &code, &fw_vars);
            }

            if custom.drives.is_empty() {
                push_drive(
                    &mut args,
                    0,
                    &bundle.disk,
                    DiskFormat::Raw,
                    DriveInterface::Virtio,
                    DriveMedia::Disk,
                    false,
                    custom.arch,
                    &mut sata_controller_added,
                );
            } else {
                for (index, drive) in custom.drives.iter().enumerate() {
                    let resolved = resolve_drive_path(folder, drive, &config_path)?;
                    push_custom_drive(
                        &mut args,
                        index,
                        drive,
                        &resolved,
                        custom.arch,
                        &mut sata_controller_added,
                    );
                }
            }
            push_display_device(&mut args, custom.arch, custom.display, width, height);
            push_input_device(&mut args, custom.arch, custom.input);
            let tcp_forward = match &effective_transport {
                AgentTransport::Tcp { guest_port, .. }
                    if custom.network.qemu_device().is_some() =>
                {
                    tcp_agent_guest_port = Some(*guest_port);
                    Some(*guest_port)
                }
                _ => None,
            };
            push_network(&mut args, custom.network, &mac, tcp_forward);
            args.extend(custom.extra_args.iter().cloned());
        }
    }

    if effective_tpm {
        push_tpm(&mut args, &runtime.swtpm_sock);
    }
    push_agent_transport(&mut args, &effective_transport, &runtime.agent_sock, host);

    // Always enforce Sheprd-owned QMP and local Unix-socket RFB display last.
    args.push("-qmp".to_owned());
    args.push(format!(
        "unix:{},server=on,wait=off",
        escape_qemu_opt_value(&runtime.qmp_sock)
    ));
    args.push("-vnc".to_owned());
    args.push(format!(
        "unix:{},lossy=off",
        escape_qemu_opt_value(&runtime.display_sock)
    ));

    Ok(LaunchSpec {
        qemu_binary,
        args,
        needs_swtpm: effective_tpm,
        swtpm_state_dir: folder.join("swtpm"),
        agent_transport: effective_transport,
        tcp_agent_guest_port,
    })
}

fn display_dimensions(display: Display, profile: KvmProfile) -> (u16, u16) {
    match display {
        Display::Fixed { width, height } => (width, height),
        Display::Fit => match profile {
            KvmProfile::LinuxDesktop => (LINUX_DEFAULT_WIDTH, LINUX_DEFAULT_HEIGHT),
            KvmProfile::Windows | KvmProfile::Custom => (FIT_WIDTH.min(1920), FIT_HEIGHT.min(1200)),
        },
    }
}

fn push_machine_and_cpu(args: &mut Vec<String>, arch: GuestArch, secure_boot: bool) {
    match arch {
        GuestArch::X86_64 => {
            let machine = if secure_boot {
                "q35,accel=kvm,smm=on"
            } else {
                "q35,accel=kvm"
            };
            args.push("-machine".to_owned());
            args.push(machine.to_owned());
            args.push("-cpu".to_owned());
            if secure_boot {
                args.push("host,hv_relaxed,hv_spinlocks=0x1fff,hv_vapic,hv_time".to_owned());
            } else {
                args.push("host".to_owned());
            }
        }
        GuestArch::Arm64 => {
            args.push("-machine".to_owned());
            args.push("virt,accel=kvm".to_owned());
            args.push("-cpu".to_owned());
            args.push("host".to_owned());
        }
    }
}

/// Escapes commas for QEMU's comma-delimited QemuOpts values (`a,b` -> `a,,b`)
/// so no path can inject additional option keys even as defense-in-depth.
fn escape_qemu_opt_value(path: &Path) -> String {
    path.display().to_string().replace(',', ",,")
}

fn push_pflash(args: &mut Vec<String>, code: &Path, vars: &Path) {
    args.push("-drive".to_owned());
    args.push(format!(
        "if=pflash,format=raw,readonly=on,file={}",
        escape_qemu_opt_value(code)
    ));
    args.push("-drive".to_owned());
    args.push(format!(
        "if=pflash,format=raw,file={}",
        escape_qemu_opt_value(vars)
    ));
}

fn push_custom_drive(
    args: &mut Vec<String>,
    index: usize,
    drive: &CustomDrive,
    resolved: &Path,
    arch: GuestArch,
    sata_controller_added: &mut bool,
) {
    push_drive(
        args,
        index,
        resolved,
        drive.format,
        drive.interface,
        drive.media,
        drive.readonly,
        arch,
        sata_controller_added,
    );
}

#[allow(clippy::too_many_arguments)]
fn push_drive(
    args: &mut Vec<String>,
    index: usize,
    path: &Path,
    format: DiskFormat,
    interface: DriveInterface,
    media: DriveMedia,
    readonly: bool,
    arch: GuestArch,
    sata_controller_added: &mut bool,
) {
    let id = format!("drive{index}");
    let ro = if readonly { ",readonly=on" } else { "" };
    let fmt = format.as_qemu_str();
    let escaped = escape_qemu_opt_value(path);
    match interface {
        DriveInterface::Virtio => {
            args.push("-drive".to_owned());
            args.push(format!("id={id},if=none,format={fmt},file={escaped}{ro}"));
            args.push("-device".to_owned());
            args.push(format!("virtio-blk-pci,drive={id}"));
        }
        DriveInterface::Sata => {
            // ARM64 `virt` has no built-in ICH9 AHCI controller (unlike x86_64
            // `q35`), so add one explicitly before attaching `ide-hd`/`ide-cd`.
            let bus = if arch == GuestArch::Arm64 {
                if !*sata_controller_added {
                    args.push("-device".to_owned());
                    args.push("ich9-ahci,id=sheprd-ahci".to_owned());
                    *sata_controller_added = true;
                }
                format!(",bus=sheprd-ahci.{index}")
            } else {
                String::new()
            };
            args.push("-drive".to_owned());
            args.push(format!("id={id},if=none,format={fmt},file={escaped}{ro}"));
            let dev = match media {
                DriveMedia::Cdrom => "ide-cd",
                DriveMedia::Disk => "ide-hd",
            };
            args.push("-device".to_owned());
            args.push(format!("{dev},drive={id}{bus}"));
        }
        DriveInterface::Nvme => {
            args.push("-drive".to_owned());
            args.push(format!("id={id},if=none,format={fmt},file={escaped}{ro}"));
            args.push("-device".to_owned());
            args.push(format!("nvme,serial=sheprd{index},drive={id}"));
        }
        DriveInterface::Ide => {
            let media_str = match media {
                DriveMedia::Cdrom => "cdrom",
                DriveMedia::Disk => "disk",
            };
            args.push("-drive".to_owned());
            args.push(format!(
                "if=ide,media={media_str},format={fmt},file={escaped}{ro}"
            ));
        }
        DriveInterface::Usb => {
            args.push("-drive".to_owned());
            args.push(format!("id={id},if=none,format={fmt},file={escaped}{ro}"));
            args.push("-device".to_owned());
            args.push(format!("usb-storage,drive={id}"));
        }
    }
}

fn push_display_device(
    args: &mut Vec<String>,
    arch: GuestArch,
    device: DisplayDevice,
    width: u16,
    height: u16,
) {
    let dev = match (arch, device) {
        (GuestArch::Arm64, DisplayDevice::VirtioVga) => "virtio-gpu-pci",
        (_, other) => other.qemu_device(),
    };
    args.push("-device".to_owned());
    if matches!(dev, "virtio-vga" | "virtio-gpu-pci") {
        args.push(format!("{dev},xres={width},yres={height}"));
    } else {
        args.push(dev.to_owned());
    }
}

fn push_input_device(args: &mut Vec<String>, arch: GuestArch, input: InputDevice) {
    match input {
        InputDevice::Ps2 => {}
        InputDevice::UsbTablet => {
            args.push("-device".to_owned());
            args.push("qemu-xhci,id=sheprd-xhci".to_owned());
            args.push("-device".to_owned());
            args.push("usb-kbd,bus=sheprd-xhci.0".to_owned());
            args.push("-device".to_owned());
            args.push("usb-tablet,bus=sheprd-xhci.0".to_owned());
        }
        InputDevice::VirtioTablet => {
            args.push("-device".to_owned());
            args.push("virtio-keyboard-pci".to_owned());
            args.push("-device".to_owned());
            args.push("virtio-tablet-pci".to_owned());
        }
    }
    let _ = arch;
}

fn push_network(
    args: &mut Vec<String>,
    model: NetworkModel,
    mac: &str,
    tcp_guest_port: Option<u16>,
) {
    let Some(device) = model.qemu_device() else {
        return;
    };
    let mut netdev = "user,id=sheprd-net0".to_owned();
    if let Some(guest_port) = tcp_guest_port {
        // Bind ephemeral port 0 directly inside QEMU so no local user can steal
        // a pre-reserved port between `prepare_runtime` and QEMU startup.
        netdev.push_str(&format!(",hostfwd=tcp:127.0.0.1:0-:{guest_port}"));
    }
    args.push("-netdev".to_owned());
    args.push(netdev);
    args.push("-device".to_owned());
    args.push(format!("{device},netdev=sheprd-net0,mac={mac}"));
}

fn push_rng(args: &mut Vec<String>) {
    args.push("-object".to_owned());
    args.push("rng-random,id=sheprd-rng,filename=/dev/urandom".to_owned());
    args.push("-device".to_owned());
    args.push("virtio-rng-pci,rng=sheprd-rng".to_owned());
}

fn push_tpm(args: &mut Vec<String>, swtpm_sock: &Path) {
    args.push("-chardev".to_owned());
    args.push(format!(
        "socket,id=sheprd-tpm,path={}",
        escape_qemu_opt_value(swtpm_sock)
    ));
    args.push("-tpmdev".to_owned());
    args.push("emulator,id=sheprd-tpm0,chardev=sheprd-tpm".to_owned());
    args.push("-device".to_owned());
    args.push("tpm-crb,tpmdev=sheprd-tpm0".to_owned());
}

fn push_serial_log(args: &mut Vec<String>, serial_log: &Path) {
    args.push("-chardev".to_owned());
    args.push(format!(
        "file,id=sheprd-serial,path={},append=on",
        escape_qemu_opt_value(serial_log)
    ));
    args.push("-serial".to_owned());
    args.push("chardev:sheprd-serial".to_owned());
}

fn push_agent_transport(
    args: &mut Vec<String>,
    transport: &AgentTransport,
    agent_sock: &Path,
    host: &HostCapabilities,
) {
    match transport {
        AgentTransport::VirtioSerial => {
            args.push("-device".to_owned());
            args.push("virtio-serial-pci,id=sheprd-vserial".to_owned());
            args.push("-chardev".to_owned());
            args.push(format!(
                "socket,id=sheprd-agent,path={},server=on,wait=off",
                escape_qemu_opt_value(agent_sock)
            ));
            args.push("-device".to_owned());
            args.push(
                "virtserialport,bus=sheprd-vserial.0,chardev=sheprd-agent,name=org.sheprd.agent.0"
                    .to_owned(),
            );
        }
        AgentTransport::Vsock if host.vhost_vsock => {
            // Guest CID derived deterministically per VM would be assigned at launch.
            args.push("-device".to_owned());
            args.push("vhost-vsock-pci,guest-cid=3".to_owned());
        }
        AgentTransport::Vsock | AgentTransport::Tcp { .. } | AgentTransport::None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, configuration::BootFiles, metadata::GuestMetadata};

    fn fake_host() -> HostCapabilities {
        let pair = FirmwarePair {
            code: PathBuf::from("/usr/share/OVMF/OVMF_CODE_4M.fd"),
            vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS_4M.fd"),
        };
        let sec = FirmwarePair {
            code: PathBuf::from("/usr/share/OVMF/OVMF_CODE_4M.secboot.fd"),
            vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS_4M.ms.fd"),
        };
        HostCapabilities {
            arch: GuestArch::X86_64,
            kvm_readable_writable: true,
            qemu: Some(PathBuf::from("/usr/bin/qemu-system-x86_64")),
            ovmf: Some(pair),
            ovmf_secboot: Some(sec),
            swtpm: Some(PathBuf::from("/usr/bin/swtpm")),
            passt: None,
            vhost_vsock: false,
        }
    }

    fn fake_runtime(dir: &Path) -> RuntimePaths {
        RuntimePaths {
            dir: dir.to_owned(),
            qmp_sock: dir.join("qmp.sock"),
            display_sock: dir.join("display.sock"),
            agent_sock: dir.join("agent.sock"),
            swtpm_sock: dir.join("swtpm.sock"),
        }
    }

    #[test]
    fn builds_linux_desktop_args_with_virtio_serial_qmp_and_rfb() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let bundle = Bundle {
            guest: GuestMetadata::linux_kvm(GuestArch::X86_64, None, false),
            boot: BootFiles::Kvm {
                identity: vec![1, 2, 3, 4],
                efi_vars: dir.path().join("efi-vars.bin"),
                seed_iso: Some(dir.path().join("seed.iso")),
                serial_log: None,
                extra_isos: Vec::new(),
            },
            disk: dir.path().join("disk.img"),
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
        let spec = build(
            dir.path(),
            &bundle,
            &fake_host(),
            &fake_runtime(dir.path()),
            None,
        );
        assert!(spec.is_ok());
        let Ok(spec) = spec else { return };
        assert!(!spec.needs_swtpm);
        let joined = spec.args.join(" ");
        assert!(joined.contains("q35,accel=kvm"));
        assert!(joined.contains("org.sheprd.agent.0"));
        assert!(joined.contains("-qmp unix:"));
        assert!(joined.contains("-vnc unix:"));
    }

    #[test]
    fn builds_windows_args_with_secure_boot_and_tpm() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let bundle = Bundle {
            guest: GuestMetadata::windows_kvm(GuestArch::X86_64, None),
            boot: BootFiles::Kvm {
                identity: vec![9, 8, 7, 6],
                efi_vars: dir.path().join("efi-vars.bin"),
                seed_iso: Some(dir.path().join("seed.iso")),
                serial_log: None,
                extra_isos: vec![PathBuf::from("/tmp/win11.iso")],
            },
            disk: dir.path().join("disk.img"),
            settings: Settings {
                cpus: 4,
                memory_gib: 8,
                display: Display::Fit,
            },
            saved: None,
            guide: None,
        };
        let spec = build(
            dir.path(),
            &bundle,
            &fake_host(),
            &fake_runtime(dir.path()),
            None,
        );
        assert!(spec.is_ok());
        let Ok(spec) = spec else { return };
        assert!(spec.needs_swtpm);
        let joined = spec.args.join(" ");
        assert!(joined.contains("smm=on"));
        assert!(joined.contains("OVMF_CODE_4M.secboot.fd"));
        assert!(joined.contains("tpm-crb"));
        assert!(joined.contains("ide-hd,drive=drive0"));
        assert!(joined.contains("e1000e"));

        // Attaching virtio-win.iso must NOT flip the boot disk controller or NIC.
        let mut with_virtio = bundle;
        if let BootFiles::Kvm { extra_isos, .. } = &mut with_virtio.boot {
            extra_isos.push(PathBuf::from("/tmp/virtio-win.iso"));
        }
        let spec_virtio = build(
            dir.path(),
            &with_virtio,
            &fake_host(),
            &fake_runtime(dir.path()),
            None,
        );
        assert!(spec_virtio.is_ok());
        if let Ok(spec_virtio) = spec_virtio {
            let joined_v = spec_virtio.args.join(" ");
            assert!(joined_v.contains("ide-hd,drive=drive0"));
            assert!(joined_v.contains("e1000e"));
            assert!(!joined_v.contains("virtio-blk-pci"));
        }
    }

    #[test]
    fn builds_custom_args_with_tcp_agent_forward() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let mut custom = QemuCustomConfig::starter(GuestArch::X86_64, None);
        custom.network = NetworkModel::Vmxnet3;
        custom.agent = AgentTransport::Tcp {
            guest_port: 7470,
            auth_token: "0123456789abcdef0123456789abcdef".to_owned(),
        };
        custom.extra_args = vec!["-smbios".to_owned(), "type=2".to_owned()];

        let bundle = Bundle {
            guest: GuestMetadata::custom_kvm(GuestArch::X86_64, custom.agent.clone()),
            boot: BootFiles::Kvm {
                identity: vec![5, 5, 5, 5],
                efi_vars: dir.path().join("efi-vars.bin"),
                seed_iso: None,
                serial_log: None,
                extra_isos: Vec::new(),
            },
            disk: dir.path().join("disk.img"),
            settings: Settings {
                cpus: 4,
                memory_gib: 8,
                display: Display::Fit,
            },
            saved: None,
            guide: None,
        };
        let spec = build(
            dir.path(),
            &bundle,
            &fake_host(),
            &fake_runtime(dir.path()),
            Some(&custom),
        );
        assert!(spec.is_ok());
        let Ok(spec) = spec else { return };
        let joined = spec.args.join(" ");
        assert!(joined.contains("vmxnet3"));
        assert!(joined.contains("hostfwd=tcp:127.0.0.1:0-:7470"));
        assert_eq!(spec.tcp_agent_guest_port, Some(7470));
        assert!(joined.contains("-smbios type=2"));
    }

    #[test]
    fn escapes_commas_in_qemu_option_paths() {
        assert_eq!(
            escape_qemu_opt_value(Path::new("/tmp/a,b/c,file=evil.img")),
            "/tmp/a,,b/c,,file=evil.img"
        );
    }

    #[test]
    fn builds_windows_args_on_arm64_with_explicit_ahci_controller() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let bundle = Bundle {
            guest: GuestMetadata::windows_kvm(GuestArch::Arm64, None),
            boot: BootFiles::Kvm {
                identity: vec![9, 9, 9, 9],
                efi_vars: dir.path().join("efi-vars.bin"),
                seed_iso: None,
                serial_log: None,
                extra_isos: vec![dir.path().join("install.iso")],
            },
            disk: dir.path().join("disk.img"),
            settings: Settings {
                cpus: 4,
                memory_gib: 8,
                display: Display::Fixed {
                    width: 1920,
                    height: 1080,
                },
            },
            saved: None,
            guide: None,
        };
        let spec = build(
            dir.path(),
            &bundle,
            &fake_host(),
            &fake_runtime(dir.path()),
            None,
        );
        assert!(spec.is_ok());
        let Ok(spec) = spec else { return };
        let joined = spec.args.join(" ");
        assert!(joined.contains("-machine virt,accel=kvm"));
        assert!(joined.contains("-device ich9-ahci,id=sheprd-ahci"));
        assert!(joined.contains("ide-hd,drive=drive0,bus=sheprd-ahci.0"));
        assert!(joined.contains("ide-cd,drive=drive1,bus=sheprd-ahci.1"));
    }
}
