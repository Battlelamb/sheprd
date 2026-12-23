//! Images: a machine set up once, that new machines start from.
//!
//! An image is a machine's disk and firmware storage, kept apart from any
//! machine so it stays as it was saved. Saving one and starting from one clone
//! the files: on APFS a clone shares its blocks with the original, so neither
//! takes real space until it changes.
//!
//! An image has no identity. Each machine made from it gets its own, so two of
//! them can run at once, and with it its own network address. Nothing else on
//! the disk changes, so an account set up in the image is there in each
//! machine, with what it logged in to as far as that survives a new identity.
//!
//! Everything here reaches the disk, so it runs off the main thread.

use super::{
    Error, Name, Result,
    configuration::new_identity_for,
    install::seed,
    metadata::{self, BootMetadata, GuestMetadata, GuestOs, KvmProfile},
    store::{
        self, AUXILIARY, DISK, EFI_VARS, FROM_IMAGE, GUEST_METADATA, GUIDE, HARDWARE, IDENTITY,
        READY, SEED_ISO, SETTINGS, STATE,
    },
};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// A name a machine or image was given by hand keeps this much room for the
/// suffix of [`unused`].
const SUFFIX_BYTES: usize = 4;

/// An image as its folder describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub name: Name,
    pub guest: GuestMetadata,
    /// What its files add up to. They are shared with what was cloned from
    /// it, so deleting it may give back less.
    pub disk_bytes: u64,
}

/// The folder that holds every image.
fn root() -> Result<PathBuf> {
    let state = sheprd_client::local_path::state_dir().ok_or(Error::NoStateDir)?;
    Ok(state.join("machine-images"))
}

/// Every image, by name.
pub fn list() -> Result<Vec<Image>> {
    list_in(&root()?)
}

fn list_in(root: &Path) -> Result<Vec<Image>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(store::read_error(root, source)),
    };
    let mut images: Vec<Image> = entries
        .flatten()
        .filter_map(|entry| {
            let name = Name::try_from(entry.file_name().into_string().ok()?).ok()?;
            let folder = entry.path();
            if !folder.join(DISK).is_file() {
                return None;
            }
            let guest = match metadata::read_in(&folder) {
                Ok(guest) => guest,
                Err(error) => {
                    tracing::warn!(%name, %error, "Skipping image folder with unreadable metadata");
                    return None;
                }
            };
            Some(Image {
                name,
                guest,
                disk_bytes: store::disk_bytes(&folder),
            })
        })
        .collect();
    images.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    Ok(images)
}

/// Keeps stopped machine `machine` as image `image`. The caller holds it, so
/// that nothing starts it meanwhile.
pub fn save(machine: &Name, image: &Name) -> Result<()> {
    save_in(&store::folder(machine)?, machine, &root()?, image)
}

fn save_in(source: &Path, machine: &Name, root: &Path, image: &Name) -> Result<()> {
    if !source.join(DISK).is_file() {
        return Err(Error::NotInstalled(source.to_owned()));
    }
    let guest = metadata::read_in(source)?;
    // Its disk only makes sense with the memory saved beside it.
    if guest.capabilities().save_restore && source.join(STATE).is_file() {
        return Err(Error::Suspended(machine.clone()));
    }
    clone_as(source, &guest, root, image, |_| Ok(()))
}

/// Makes machine `name` from image `image`, with an identity of its own. An
/// image whose agent was seen set up makes a machine without a setup guide;
/// one saved before Sheprd kept that note opens its guide once the agent
/// says it is needed ([`crate::guide::Opening::Quiet`]).
pub fn create(name: &Name, image: &Name) -> Result<()> {
    let source = root()?.join(image.as_str());
    if !source.join(DISK).is_file() {
        return Err(Error::ImageNotFound(image.clone()));
    }
    let guest = metadata::read_in(&source)?;
    let identity = new_identity_for(&guest.boot);
    create_in(&source, image, &store::root()?, name, &identity)
}

fn create_in(source: &Path, image: &Name, root: &Path, name: &Name, identity: &[u8]) -> Result<()> {
    if !source.join(DISK).is_file() {
        return Err(Error::ImageNotFound(image.clone()));
    }
    let guest = metadata::read_in(source)?;
    let ready = source.join(READY).is_file();
    clone_as(source, &guest, root, name, |staging| {
        let path = staging.join(IDENTITY);
        fs::write(&path, identity).map_err(|source| store::write_error(&path, source))?;
        if matches!(
            guest.boot,
            BootMetadata::AppleLinuxEfi { .. }
                | BootMetadata::LinuxKvm {
                    profile: KvmProfile::LinuxDesktop,
                    ..
                }
        ) {
            let seed_path = staging.join(SEED_ISO);
            seed::write_clone_iso(&seed_path, name, identity)
                .map_err(|source| store::write_error(&seed_path, source))?;
        }
        if ready || guest.os != GuestOs::Macos {
            return Ok(());
        }
        let guide = staging.join(GUIDE);
        fs::write(&guide, FROM_IMAGE).map_err(|source| store::write_error(&guide, source))
    })
}

/// Deletes image `image`. What was made from it is not touched.
pub fn delete(image: &Name) -> Result<()> {
    store::delete_folder(&root()?.join(image.as_str()))
}

/// Renames image `image`.
pub fn rename(image: &Name, new_name: &Name) -> Result<()> {
    store::rename_folder(&root()?, image, new_name)
}

/// Clones stopped machine `source` into a new machine `name` with a fresh
/// identity, leaving `source` untouched.
pub fn fork(source: &Name, name: &Name) -> Result<()> {
    let source_folder = store::folder(source)?;
    if !source_folder.join(DISK).is_file() {
        return Err(Error::NotInstalled(source_folder));
    }
    let guest = metadata::read_in(&source_folder)?;
    if guest.capabilities().save_restore && source_folder.join(STATE).is_file() {
        return Err(Error::Suspended(source.clone()));
    }
    let identity = new_identity_for(&guest.boot);
    create_in(&source_folder, source, &store::root()?, name, &identity)
}

/// Clones what machines and images share into `root/name`, which appears
/// whole or not at all: it is built under a name no listing reads.
fn clone_as(
    source: &Path,
    guest: &GuestMetadata,
    root: &Path,
    name: &Name,
    finish: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let target = root.join(name.as_str());
    if target.exists() {
        return Err(Error::Exists(name.clone()));
    }
    fs::create_dir_all(root).map_err(|source| store::write_error(root, source))?;
    let staging = tempfile::Builder::new()
        .prefix(".new-")
        .tempdir_in(root)
        .map_err(|source| store::write_error(root, source))?;
    let required: &[&str] = match guest.boot {
        BootMetadata::AppleMacos => &[AUXILIARY, DISK, HARDWARE],
        BootMetadata::AppleLinuxEfi { .. } => &[DISK, EFI_VARS],
        BootMetadata::LinuxKvm {
            profile: KvmProfile::Custom,
            ..
        } => &[DISK],
        BootMetadata::LinuxKvm { .. } => &[DISK, EFI_VARS],
    };
    for file in required {
        clone_file(&source.join(file), &staging.path().join(file))?;
    }
    let optional: &[&str] = match guest.boot {
        BootMetadata::LinuxKvm {
            profile: KvmProfile::Custom,
            ..
        } => &[EFI_VARS, GUEST_METADATA, READY, SETTINGS, "qemu.json"],
        _ => &[GUEST_METADATA, READY, SETTINGS, "qemu.json"],
    };
    for file in optional {
        match clone_file(&source.join(file), &staging.path().join(file)) {
            Err(Error::Read { source, .. }) if source.kind() == ErrorKind::NotFound => {}
            cloned => cloned?,
        }
    }
    // Preserve Windows 11 / TPM-enabled guest TPM 2.0 state so cloned machines
    // keep BitLocker/Credential Guard/TPM keys consistent with their disk.
    let swtpm_src = source.join("swtpm");
    if swtpm_src.is_dir() {
        copy_dir_files(&swtpm_src, &staging.path().join("swtpm"))?;
    }
    #[cfg(target_os = "linux")]
    if matches!(
        guest.boot,
        BootMetadata::LinuxKvm {
            profile: KvmProfile::Custom,
            ..
        }
    ) && source.join(super::backend::kvm::custom::FILE).is_file()
    {
        clone_custom_assets(source, staging.path())?;
    }
    finish(staging.path())?;
    fs::rename(staging.path(), &target).map_err(|source| match source.kind() {
        ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => Error::Exists(name.clone()),
        _ => store::write_error(&target, source),
    })
}

/// Recursively clones regular files inside `from` into `to` (skipping sockets
/// and symlinks, e.g. for `swtpm/` TPM 2.0 state directories).
fn copy_dir_files(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to).map_err(|source| store::write_error(to, source))?;
    let entries = fs::read_dir(from).map_err(|source| store::read_error(from, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| store::read_error(from, source))?;
        let file_type = entry
            .file_type()
            .map_err(|source| store::read_error(&entry.path(), source))?;
        let src_path = entry.path();
        let dst_path = to.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_files(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            clone_file(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Clones machine-local relative drives and firmware files declared in
/// `qemu.json` so cloned Custom VMs keep every attached disk and NVRAM file.
#[cfg(target_os = "linux")]
fn clone_custom_assets(source: &Path, staging: &Path) -> Result<()> {
    use std::collections::BTreeSet;
    let custom = super::backend::kvm::custom::read_in(source)?;
    let mut relatives = BTreeSet::new();
    for drive in &custom.drives {
        let path = Path::new(&drive.file);
        if !path.is_absolute() {
            relatives.insert(path.to_path_buf());
        }
    }
    if let Some(firmware) = &custom.firmware {
        for firmware_path in [&firmware.code, &firmware.vars].into_iter().flatten() {
            let path = Path::new(firmware_path);
            if !path.is_absolute() {
                relatives.insert(path.to_path_buf());
            }
        }
    }
    for rel in relatives {
        if rel == Path::new(DISK) || rel == Path::new(EFI_VARS) {
            continue;
        }
        let src = source.join(&rel);
        if !src.is_file() {
            continue;
        }
        let dst = staging.join(&rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|source| store::write_error(parent, source))?;
        }
        clone_file(&src, &dst)?;
    }
    Ok(())
}

/// Copies `from` to `to`, using copy-on-write reflinks on filesystems that
/// support `FICLONE` (btrfs, XFS, bcachefs, APFS) and preserving sparse holes
/// on Linux when reflinks are unavailable (e.g. ext4).
fn clone_file(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::metadata(from).map_err(|source| store::read_error(from, source))?;
    #[cfg(target_os = "linux")]
    {
        if try_reflink_linux(from, to)? {
            return Ok(());
        }
        if meta.len() >= (1 << 20) {
            return copy_sparse_linux(from, to, meta.len());
        }
    }
    let _ = meta;
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|source| store::write_error(to, source))
}

#[cfg(target_os = "linux")]
fn try_reflink_linux(from: &Path, to: &Path) -> Result<bool> {
    let src = fs::File::open(from).map_err(|source| store::read_error(from, source))?;
    let dst = fs::File::create(to).map_err(|source| store::write_error(to, source))?;
    match rustix::fs::ioctl_ficlone(&dst, &src) {
        Ok(()) => Ok(true),
        Err(
            rustix::io::Errno::OPNOTSUPP
            | rustix::io::Errno::XDEV
            | rustix::io::Errno::INVAL
            | rustix::io::Errno::NOSYS
            | rustix::io::Errno::ISDIR
            | rustix::io::Errno::BADF,
        ) => {
            drop(dst);
            let _ = fs::remove_file(to);
            Ok(false)
        }
        Err(errno) => {
            drop(dst);
            let _ = fs::remove_file(to);
            Err(store::write_error(to, std::io::Error::from(errno)))
        }
    }
}

#[cfg(target_os = "linux")]
fn copy_sparse_linux(from: &Path, to: &Path, len: u64) -> Result<()> {
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
    let mut src = fs::File::open(from).map_err(|source| store::read_error(from, source))?;
    let mut dst = fs::File::create(to).map_err(|source| store::write_error(to, source))?;
    dst.set_len(len)
        .map_err(|source| store::write_error(to, source))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut offset: u64 = 0;
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|source| store::read_error(from, source))?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if chunk.iter().any(|&b| b != 0) {
            dst.seek(SeekFrom::Start(offset))
                .map_err(|source| store::write_error(to, source))?;
            dst.write_all(chunk)
                .map_err(|source| store::write_error(to, source))?;
        }
        offset = offset.saturating_add(n as u64);
    }
    Ok(())
}

/// `base`, or `base-2` and on, the first of them `taken` does not know.
pub fn unused(base: &Name, taken: impl Fn(&str) -> bool) -> Option<Name> {
    if !taken(base.as_str()) {
        return Some(base.clone());
    }
    let room = super::MAX_NAME_BYTES - SUFFIX_BYTES;
    // Names are ASCII, so any byte is a boundary.
    let stem = &base.as_str()[..base.as_str().len().min(room)];
    (2..1000)
        .map(|number| format!("{stem}-{number}")) // i18n: data
        .find(|name| !taken(name))
        .and_then(|name| Name::try_from(name).ok())
}

#[cfg(test)]
mod tests;
