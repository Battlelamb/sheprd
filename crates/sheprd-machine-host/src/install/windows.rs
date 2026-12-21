//! Atomic staging for Windows 11 desktop VMs on Linux KVM.
//!
//! Configures UEFI Secure Boot (`OVMF_VARS_4M.ms.fd`), per-VM `swtpm` TPM 2.0
//! state directory, a sparse 64 GiB `disk.img`, and attaches the user-supplied
//! Windows 11 ISO (`install.iso`).

use super::{STAGING, forget_abandoned, linux::publish_in};
use crate::{
    Display, Error, Limits, Name, Result, Settings,
    backend::kvm,
    metadata::{self, GuestArch, GuestMetadata, GuestOs, ImageIdentity},
    store::{self, DISK, EFI_VARS, IDENTITY},
};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

/// Default sparse disk size for Windows 11 (64 GiB).
const DEFAULT_DISK_BYTES: u64 = 64 << 30;
const DEFAULT_CPUS: u16 = 4;
const DEFAULT_MEMORY_GIB: u16 = 8;
const INSTALL_ISO: &str = "install.iso";

/// Creates and publishes a new Windows 11 KVM machine `name` backed by
/// user-supplied `iso_path`.
pub fn create(name: &Name, iso_path: &Path) -> Result<PathBuf> {
    let host = kvm::HostCapabilities::probe();
    if !host.can_run_windows() {
        return Err(Error::Framework(host.missing_for_windows().join("; ")));
    }
    let root = store::root()?;
    let identity = kvm::new_identity();
    let limits = Limits::host_for_guest(GuestOs::Windows);
    let staging = prepare_in(&root, name, iso_path, &identity, &limits, |efi_vars| {
        kvm::create_efi_vars(efi_vars, true)
    })?;
    publish_in(staging, &root, name)
}

/// Pure staging helper testable with a custom Secure Boot EFI factory.
pub fn prepare_in(
    root: &Path,
    name: &Name,
    iso_path: &Path,
    identity: &[u8],
    limits: &Limits,
    create_efi: impl FnOnce(&Path) -> Result<()>,
) -> Result<tempfile::TempDir> {
    if root.join(name.as_str()).exists() {
        return Err(Error::Exists(name.clone()));
    }
    let canonical_iso = fs::canonicalize(iso_path).map_err(|source| Error::Read {
        path: iso_path.to_owned(),
        source,
    })?;
    if !canonical_iso.is_file() {
        return Err(Error::Read {
            path: iso_path.to_owned(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Windows installer ISO not found",
            ),
        });
    }
    let has_iso_ext = canonical_iso
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("iso") || ext.eq_ignore_ascii_case("img"));
    if !has_iso_ext {
        return Err(Error::InvalidMetadata {
            path: canonical_iso,
            reason: "Windows installer path must resolve to an .iso or .img file".to_owned(),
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

    let image = iso_path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|file| ImageIdentity {
            id: "windows-11".to_owned(),
            version: Some(file.to_owned()),
            sha256: None,
        });
    let guest = GuestMetadata::windows_kvm(GuestArch::host(), image);
    metadata::write_in(folder, &guest)?;

    let settings = Settings {
        cpus: DEFAULT_CPUS.clamp(*limits.cpus.start(), *limits.cpus.end()),
        memory_gib: DEFAULT_MEMORY_GIB.clamp(*limits.memory_gib.start(), *limits.memory_gib.end()),
        display: Display::Fixed {
            width: 1920,
            height: 1080,
        },
    };
    store::write_settings(folder, &settings)?;

    create_efi(&folder.join(EFI_VARS))?;

    let swtpm_dir = folder.join("swtpm");
    fs::create_dir_all(&swtpm_dir).map_err(|source| store::write_error(&swtpm_dir, source))?;

    // Symlink the validated read-only installer ISO so a 6 GiB ISO is not duplicated.
    let link_path = folder.join(INSTALL_ISO);
    symlink(&canonical_iso, &link_path).map_err(|source| store::write_error(&link_path, source))?;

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
    fn stages_windows_vm_with_secure_boot_tpm_and_iso_link() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let iso = dir.path().join("Win11.iso");
        assert!(fs::write(&iso, b"fake-iso").is_ok());

        let name = Name::try_from("win11-dev".to_owned()).ok();
        let Some(name) = name else { return };
        let limits = Limits::of_for_guest(8, 32 << 30, GuestOs::Windows);

        let staging = prepare_in(dir.path(), &name, &iso, &[9, 8, 7, 6], &limits, |efi| {
            fs::write(efi, b"secboot-vars").map_err(|source| store::write_error(efi, source))
        });
        assert!(staging.is_ok());
        let Ok(staging) = staging else { return };
        let folder = staging.path();
        assert!(folder.join(DISK).is_file());
        assert!(folder.join(EFI_VARS).is_file());
        assert!(folder.join("swtpm").is_dir());
        assert!(folder.join(INSTALL_ISO).exists());
        let guest = metadata::read_in(folder).ok();
        assert_eq!(guest.map(|g| g.os), Some(GuestOs::Windows));
    }

    #[test]
    fn rejects_non_iso_and_symlinked_secret_paths() {
        let dir = tempfile::tempdir().ok();
        let Some(dir) = dir else { return };
        let secret = dir.path().join("id_rsa");
        assert!(fs::write(&secret, b"private-key").is_ok());
        let fake_iso = dir.path().join("Win11.iso");
        assert!(symlink(&secret, &fake_iso).is_ok());

        let name = Name::try_from("win11-bad".to_owned()).ok();
        let Some(name) = name else { return };
        let limits = Limits::of_for_guest(8, 32 << 30, GuestOs::Windows);

        for bad in [&secret, &fake_iso] {
            let err = prepare_in(dir.path(), &name, bad, &[1, 2, 3, 4], &limits, |efi| {
                fs::write(efi, b"vars").map_err(|source| store::write_error(efi, source))
            });
            assert!(matches!(err, Err(Error::InvalidMetadata { .. })), "{bad:?}");
        }
    }
}
