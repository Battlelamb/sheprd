//! Linux QEMU/KVM host backend: deterministic QEMU arguments, custom
//! profiles, host capability probing, and QEMU, QMP and `swtpm` process
//! supervision. Running a machine and drawing it are the app's.

pub mod args;
pub mod custom;
pub mod probe;
pub mod process;
pub mod qmp;
pub mod swtpm;

use crate::{Error, Result, store};
use std::path::Path;

pub use probe::HostCapabilities;

/// Generates a fresh 16-byte random machine identity for deterministic MAC
/// address and cloud-init `instance-id` derivation.
pub fn new_identity() -> Vec<u8> {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.to_vec()
}

/// Copies the host OVMF/AAVMF NVRAM template into `efi_vars` so each VM gets
/// its own writable UEFI variable store.
pub fn create_efi_vars(efi_vars: &Path, secure_boot: bool) -> Result<()> {
    let host = HostCapabilities::probe();
    let pair = if secure_boot {
        host.ovmf_secboot
            .as_ref()
            .ok_or_else(|| Error::Framework(host.missing_for_windows().join("; ")))?
    } else {
        host.ovmf
            .as_ref()
            .ok_or_else(|| Error::Framework(host.missing_for_linux().join("; ")))?
    };
    std::fs::copy(&pair.vars_template, efi_vars)
        .map(|_| ())
        .map_err(|source| store::write_error(efi_vars, source))
}
