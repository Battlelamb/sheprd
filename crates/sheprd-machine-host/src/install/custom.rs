//! Atomic staging for Bring-Your-Own / Custom QEMU/KVM virtual machines on Linux.
//!
//! Creates a clean machine folder containing a sparse `disk.img`, writable
//! `efi-vars.bin`, `guest.json` (`os: "custom"`), `machine.json`, and a
//! starter user-editable `qemu.json` so power users can attach their own
//! firmware, EFI disks, ISOs, or device profiles.

use super::{STAGING, forget_abandoned, linux::publish_in};
use crate::{
    Display, Error, Limits, Name, Result, Settings,
    backend::kvm::{self, custom::QemuCustomConfig},
    metadata::{self, AgentTransport, GuestArch, GuestMetadata, GuestOs},
    store::{self, DISK, EFI_VARS, IDENTITY},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Default sparse disk size for a new Custom VM (32 GiB).
const DEFAULT_DISK_BYTES: u64 = 32 << 30;
const DEFAULT_CPUS: u16 = 4;
const DEFAULT_MEMORY_GIB: u16 = 4;

/// Creates and publishes a new Custom QEMU/KVM machine `name`, optionally
/// attaching read-only installer `iso`.
pub fn create(name: &Name, iso: Option<PathBuf>) -> Result<PathBuf> {
    let root = store::root()?;
    let identity = kvm::new_identity();
    let limits = Limits::host_for_guest(GuestOs::Custom);
    let staging = prepare_in(
        &root,
        name,
        iso.as_deref(),
        &identity,
        &limits,
        |efi_vars| kvm::create_efi_vars(efi_vars, false),
    )?;
    publish_in(staging, &root, name)
}

/// Pure staging helper testable with a custom EFI factory.
pub fn prepare_in(
    root: &Path,
    name: &Name,
    iso: Option<&Path>,
    identity: &[u8],
    limits: &Limits,
    create_efi: impl FnOnce(&Path) -> Result<()>,
) -> Result<tempfile::TempDir> {
    if root.join(name.as_str()).exists() {
        return Err(Error::Exists(name.clone()));
    }
    if let Some(iso_path) = iso
        && !iso_path.is_file()
    {
        return Err(Error::Read {
            path: iso_path.to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "ISO file not found"),
        });
    }
    fs::create_dir_all(root).map_err(|source| store::write_error(root, source))?;
    forget_abandoned(root);
    let staging = tempfile::Builder::new()
        .prefix(STAGING)
        .tempdir_in(root)
        .map_err(|source| store::write_error(root, source))?;
    let folder = staging.path();

    let id_path = folder.join(IDENTITY);
    fs::write(&id_path, identity).map_err(|source| store::write_error(&id_path, source))?;

    let arch = GuestArch::host();
    let guest = GuestMetadata::custom_kvm(arch, AgentTransport::VirtioSerial);
    metadata::write_in(folder, &guest)?;

    let settings = Settings {
        cpus: DEFAULT_CPUS.clamp(*limits.cpus.start(), *limits.cpus.end()),
        memory_gib: DEFAULT_MEMORY_GIB.clamp(*limits.memory_gib.start(), *limits.memory_gib.end()),
        display: Display::Fixed {
            width: 1280,
            height: 800,
        },
    };
    store::write_settings(folder, &settings)?;

    let iso_str = match iso {
        Some(iso_path) => {
            let canonical =
                fs::canonicalize(iso_path).map_err(|source| store::read_error(iso_path, source))?;
            Some(
                canonical
                    .to_str()
                    .ok_or_else(|| Error::InvalidMetadata {
                        path: canonical.clone(),
                        reason: "ISO path must be valid UTF-8".to_owned(),
                    })?
                    .to_owned(),
            )
        }
        None => None,
    };
    let qemu_cfg = QemuCustomConfig::starter(arch, iso_str);
    kvm::custom::write_in(folder, &qemu_cfg)?;

    create_efi(&folder.join(EFI_VARS))?;

    let disk = folder.join(DISK);
    fs::File::create(&disk)
        .and_then(|file| file.set_len(DEFAULT_DISK_BYTES))
        .map_err(|source| store::write_error(&disk, source))?;

    Ok(staging)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_custom_vm_with_starter_qemu_json() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let name = Name::try_from("custom-vm".to_owned()).ok();
        let Some(name) = name else { return };
        let limits = Limits::of_for_guest(8, 32 << 30, GuestOs::Custom);

        let staging = prepare_in(dir.path(), &name, None, &[1, 2, 3, 4], &limits, |efi| {
            fs::write(efi, b"vars").map_err(|source| store::write_error(efi, source))
        });
        assert!(staging.is_ok());
        let Ok(staging) = staging else { return };
        let folder = staging.path();
        assert!(folder.join(DISK).is_file());
        assert!(folder.join(EFI_VARS).is_file());
        assert!(folder.join(kvm::custom::FILE).is_file());
        let guest = metadata::read_in(folder).ok();
        assert_eq!(guest.map(|g| g.os), Some(GuestOs::Custom));
    }
}
