//! Host virtualization preflight checks on Linux (`/dev/kvm`, QEMU, OVMF,
//! `swtpm`, `passt`, and `/dev/vhost-vsock`).
//!
//! Runs off the UI thread so Settings and VM starts can report concrete,
//! actionable missing-dependency hints instead of opaque spawn errors.

use crate::metadata::GuestArch;
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
};

/// Firmware code + writable NVRAM template pair for UEFI boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwarePair {
    pub code: PathBuf,
    pub vars_template: PathBuf,
}

/// Discovered host virtualization capabilities on this Linux computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostCapabilities {
    pub arch: GuestArch,
    pub kvm_readable_writable: bool,
    pub qemu: Option<PathBuf>,
    pub ovmf: Option<FirmwarePair>,
    pub ovmf_secboot: Option<FirmwarePair>,
    pub swtpm: Option<PathBuf>,
    pub passt: Option<PathBuf>,
    pub vhost_vsock: bool,
}

impl HostCapabilities {
    /// Probes this Linux host's virtualization stack.
    pub fn probe() -> Self {
        let arch = GuestArch::host();
        Self {
            arch,
            kvm_readable_writable: device_rw(Path::new("/dev/kvm")),
            qemu: find_qemu(arch),
            ovmf: find_ovmf(arch, false),
            ovmf_secboot: find_ovmf(arch, true),
            swtpm: find_in_path("swtpm"),
            passt: find_in_path("passt"),
            vhost_vsock: device_rw(Path::new("/dev/vhost-vsock")),
        }
    }

    /// Whether basic KVM + QEMU + UEFI virtualization can run Linux/Custom VMs.
    pub fn can_run_linux(&self) -> bool {
        self.kvm_readable_writable && self.qemu.is_some() && self.ovmf.is_some()
    }

    /// Whether Windows 11 (UEFI Secure Boot + TPM 2.0) prerequisites are met.
    pub fn can_run_windows(&self) -> bool {
        self.can_run_linux() && self.ovmf_secboot.is_some() && self.swtpm.is_some()
    }

    /// Human-readable missing prerequisites for Linux/Custom VMs.
    pub fn missing_for_linux(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if !self.kvm_readable_writable {
            missing.push(
                "/dev/kvm is not readable/writable (enable virtualization in BIOS/UEFI or check kvm permissions)"
                    .to_owned(),
            );
        }
        if self.qemu.is_none() {
            missing.push(format!(
                "{} is not installed (install qemu-system-x86 / qemu-kvm)",
                qemu_binary_name(self.arch)
            ));
        }
        if self.ovmf.is_none() {
            missing.push(
                "UEFI firmware (OVMF / AAVMF) is not installed (install ovmf / edk2-ovmf)"
                    .to_owned(),
            );
        }
        missing
    }

    /// Human-readable missing prerequisites for Windows 11 VMs.
    pub fn missing_for_windows(&self) -> Vec<String> {
        let mut missing = self.missing_for_linux();
        if self.ovmf_secboot.is_none() {
            missing.push(
                "OVMF Secure Boot firmware (OVMF_CODE_4M.secboot.fd + OVMF_VARS_4M.ms.fd) is missing"
                    .to_owned(),
            );
        }
        if self.swtpm.is_none() {
            missing.push("swtpm (TPM 2.0 emulator) is not installed (install swtpm)".to_owned());
        }
        missing
    }
}

pub fn qemu_binary_name(arch: GuestArch) -> &'static str {
    match arch {
        GuestArch::X86_64 => "qemu-system-x86_64",
        GuestArch::Arm64 => "qemu-system-aarch64",
    }
}

pub fn find_qemu(arch: GuestArch) -> Option<PathBuf> {
    find_in_path(qemu_binary_name(arch))
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn device_rw(path: &Path) -> bool {
    OpenOptions::new().read(true).write(true).open(path).is_ok()
}

/// Searches standard Linux distribution locations for OVMF/AAVMF firmware pairs.
pub fn find_ovmf(arch: GuestArch, secure_boot: bool) -> Option<FirmwarePair> {
    let candidates: &[(&str, &str)] = match (arch, secure_boot) {
        (GuestArch::X86_64, false) => &[
            (
                "/usr/share/OVMF/OVMF_CODE_4M.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.fd",
            ),
            (
                "/usr/share/OVMF/OVMF_CODE.fd",
                "/usr/share/OVMF/OVMF_VARS.fd",
            ),
            (
                "/usr/share/edk2/x64/OVMF_CODE.4m.fd",
                "/usr/share/edk2/x64/OVMF_VARS.4m.fd",
            ),
            (
                "/usr/share/edk2/x64/OVMF_CODE.fd",
                "/usr/share/edk2/x64/OVMF_VARS.fd",
            ),
            (
                "/usr/share/edk2/ovmf/OVMF_CODE.fd",
                "/usr/share/edk2/ovmf/OVMF_VARS.fd",
            ),
            (
                "/usr/share/qemu/ovmf-x86_64-4m-code.bin",
                "/usr/share/qemu/ovmf-x86_64-4m-vars.bin",
            ),
        ],
        // Only accept Secure Boot pairs with pre-enrolled UEFI/Microsoft keys
        // so Windows 11 never silently boots in unenrolled setup mode.
        (GuestArch::X86_64, true) => &[
            (
                "/usr/share/OVMF/OVMF_CODE_4M.secboot.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.ms.fd",
            ),
            (
                "/usr/share/OVMF/OVMF_CODE_4M.ms.fd",
                "/usr/share/OVMF/OVMF_VARS_4M.ms.fd",
            ),
            (
                "/usr/share/edk2/ovmf/OVMF_CODE.secboot.fd",
                "/usr/share/edk2/ovmf/OVMF_VARS.secboot.fd",
            ),
            (
                "/usr/share/qemu/ovmf-x86_64-smm-ms-code.bin",
                "/usr/share/qemu/ovmf-x86_64-smm-ms-vars.bin",
            ),
        ],
        (GuestArch::Arm64, false) => &[
            (
                "/usr/share/AAVMF/AAVMF_CODE.no-secboot.fd",
                "/usr/share/AAVMF/AAVMF_VARS.fd",
            ),
            (
                "/usr/share/AAVMF/AAVMF_CODE.fd",
                "/usr/share/AAVMF/AAVMF_VARS.fd",
            ),
            (
                "/usr/share/edk2/aarch64/QEMU_EFI-pflash.raw",
                "/usr/share/edk2/aarch64/vars-template-pflash.raw",
            ),
            (
                "/usr/share/qemu-efi-aarch64/QEMU_EFI.fd",
                "/usr/share/AAVMF/AAVMF_VARS.fd",
            ),
        ],
        // Only accept enrolled Secure Boot AAVMF pairs on ARM64; never fall
        // back to unenrolled AAVMF_CODE.fd/AAVMF_VARS.fd.
        (GuestArch::Arm64, true) => &[
            (
                "/usr/share/AAVMF/AAVMF_CODE.ms.fd",
                "/usr/share/AAVMF/AAVMF_VARS.ms.fd",
            ),
            (
                "/usr/share/edk2/aarch64/QEMU_EFI.secboot.fd",
                "/usr/share/edk2/aarch64/vars-template-pflash.secboot.raw",
            ),
        ],
    };
    find_ovmf_in(candidates)
}

fn find_ovmf_in(candidates: &[(&str, &str)]) -> Option<FirmwarePair> {
    candidates.iter().find_map(|(code, vars)| {
        let code = PathBuf::from(code);
        let vars_template = PathBuf::from(vars);
        (code.is_file() && vars_template.is_file()).then_some(FirmwarePair {
            code,
            vars_template,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_hints_name_every_absent_dependency() {
        let caps = HostCapabilities {
            arch: GuestArch::X86_64,
            kvm_readable_writable: false,
            qemu: None,
            ovmf: None,
            ovmf_secboot: None,
            swtpm: None,
            passt: None,
            vhost_vsock: false,
        };
        assert!(!caps.can_run_linux());
        assert!(!caps.can_run_windows());
        assert_eq!(caps.missing_for_linux().len(), 3);
        assert_eq!(caps.missing_for_windows().len(), 5);
    }

    #[test]
    fn capabilities_report_ready_when_stack_present() {
        let pair = FirmwarePair {
            code: PathBuf::from("/usr/share/OVMF/OVMF_CODE_4M.fd"),
            vars_template: PathBuf::from("/usr/share/OVMF/OVMF_VARS_4M.fd"),
        };
        let caps = HostCapabilities {
            arch: GuestArch::X86_64,
            kvm_readable_writable: true,
            qemu: Some(PathBuf::from("/usr/bin/qemu-system-x86_64")),
            ovmf: Some(pair.clone()),
            ovmf_secboot: Some(pair),
            swtpm: Some(PathBuf::from("/usr/bin/swtpm")),
            passt: None,
            vhost_vsock: false,
        };
        assert!(caps.can_run_linux());
        assert!(caps.can_run_windows());
        assert!(caps.missing_for_linux().is_empty());
        assert!(caps.missing_for_windows().is_empty());
    }
}
