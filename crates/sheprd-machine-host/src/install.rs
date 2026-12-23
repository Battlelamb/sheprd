//! Making a machine's files: downloads, staging folders, and the installers
//! for macOS, Linux, Windows, and custom guests. Driving an install and
//! showing its progress is the app's.

#[cfg(target_os = "macos")]
pub mod apple;
#[cfg(target_os = "linux")]
pub mod custom;
pub mod download;
mod error;
pub mod linux;
mod qcow2;
pub mod seed;
#[cfg(target_os = "linux")]
pub mod windows;

pub use error::Error;

#[cfg(target_os = "macos")]
use crate::store;
#[cfg(target_os = "macos")]
use crate::{
    Limits, Name, Settings,
    configuration::new_identity,
    store::{GUIDE, HARDWARE, IDENTITY},
};
use crate::{Result, store::DISK};
#[cfg(target_os = "macos")]
use apple::Release;
#[cfg(target_os = "macos")]
use std::io::ErrorKind;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// What a new machine's disk can grow to on macOS. The file is sparse: it takes
/// only what macOS and its files fill.
#[cfg(target_os = "macos")]
const DISK_BYTES: u64 = 64 << 30;
/// A staging folder this old was left by an install that never finished,
/// as when the app quit during one.
const ABANDONED: Duration = Duration::from_secs(60 * 60);
pub const STAGING: &str = ".install-";

/// The folder downloads wait in, beside the machines.
pub fn downloads() -> Result<PathBuf> {
    let state = sheprd_client::local_path::state_dir().ok_or(crate::Error::NoStateDir)?;
    Ok(state.join("machine-downloads"))
}

/// The file whose lock one macOS install holds, in the downloads folder.
#[cfg(target_os = "macos")]
const MACOS_LOCK: &str = ".macos-install.lock";

/// Takes the lock for making a Mac, held until the file is dropped. Sheprd
/// and the broker share the download, so only one of them makes one at a time.
#[cfg(target_os = "macos")]
pub fn lock_macos() -> Result<fs::File> {
    lock(&downloads()?, MACOS_LOCK)
}

/// Takes the install lock `file` in `downloads`, held until the file is
/// dropped; the system releases it if the process dies.
fn lock(downloads: &Path, file: &str) -> Result<fs::File> {
    fs::create_dir_all(downloads).map_err(|source| download::file_error(downloads, source))?;
    let path = downloads.join(file);
    let file = fs::File::create(&path).map_err(|source| download::file_error(&path, source))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(Error::AnotherInstall.into()),
        Err(fs::TryLockError::Error(source)) => Err(download::file_error(&path, source).into()),
    }
}

/// Deletes downloads of other builds sharing `image`'s format (`.ipsw` vs
/// `.img`), so macOS and Linux downloads do not delete each other.
pub fn forget_other_downloads(image: &Path) {
    let (Some(folder), Some(keep)) = (image.parent(), image.file_name()) else {
        return;
    };
    let ext = image.extension().and_then(|e| e.to_str());
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let partial = download::partial(image);
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name() == Some(keep) || path == partial {
            continue;
        }
        let same_kind = ext.is_none_or(|ext| {
            let name = entry.file_name();
            let text = name.to_string_lossy();
            text.ends_with(&format!(".{ext}")) || text.ends_with(&format!(".{ext}.part"))
        });
        if same_kind {
            let _ = fs::remove_file(path);
        }
    }
}

/// The settings a new machine starts with: the defaults, within what this
/// Mac allows and above what macOS needs.
#[cfg(target_os = "macos")]
fn first_settings(release: &Release, limits: &Limits) -> Settings {
    let defaults = Settings::default();
    let min_memory_gib =
        u16::try_from(release.min_memory_bytes.div_ceil(1 << 30)).unwrap_or(u16::MAX);
    Settings {
        cpus: defaults
            .cpus
            .clamp(*limits.cpus.start(), *limits.cpus.end())
            .max(release.min_cpus),
        memory_gib: defaults
            .memory_gib
            .clamp(*limits.memory_gib.start(), *limits.memory_gib.end())
            .max(min_memory_gib),
        display: defaults.display,
    }
}

/// Lays out machine `name`'s files, but for its firmware storage, in a folder
/// no listing reads. It is deleted if the install does not finish.
#[cfg(target_os = "macos")]
pub fn prepare(name: &Name, release: &Release) -> Result<tempfile::TempDir> {
    let root = store::root()?;
    if root.join(name.as_str()).exists() {
        return Err(crate::Error::Exists(name.clone()));
    }
    fs::create_dir_all(&root).map_err(|source| store::write_error(&root, source))?;
    forget_abandoned(&root);
    let staging = tempfile::Builder::new()
        .prefix(STAGING)
        .tempdir_in(&root)
        .map_err(|source| store::write_error(&root, source))?;
    let folder = staging.path();
    let write = |file: &str, bytes: &[u8]| {
        let path = folder.join(file);
        fs::write(&path, bytes).map_err(|source| store::write_error(&path, source))
    };
    write(HARDWARE, &release.hardware)?;
    write(IDENTITY, &new_identity())?;
    write(GUIDE, b"")?;
    store::write_settings(folder, &first_settings(release, &Limits::host()))?;
    let disk = folder.join(DISK);
    fs::File::create(&disk)
        .and_then(|file| file.set_len(DISK_BYTES))
        .map_err(|source| store::write_error(&disk, source))?;
    Ok(staging)
}

/// Deletes staging folders an install left when the app quit during it.
pub fn forget_abandoned(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let staged = entry.file_name().to_string_lossy().starts_with(STAGING);
        let idle = fs::metadata(path.join(DISK))
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_none_or(|idle| idle > ABANDONED);
        if staged && idle {
            let _ = fs::remove_dir_all(path);
        }
    }
}

/// Puts the installed machine where listings find it, and deletes the
/// download it came from.
#[cfg(target_os = "macos")]
pub fn finish(staging: tempfile::TempDir, name: &Name, image: &Path) -> Result<()> {
    let target = store::folder(name)?;
    let source = staging.path().to_owned();
    fs::rename(&source, &target).map_err(|error| match error.kind() {
        ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty => {
            crate::Error::Exists(name.clone())
        }
        _ => store::write_error(&target, error),
    })?;
    // Moved, so there is nothing left for it to delete.
    let _ = staging.keep();
    if let Err(error) = fs::remove_file(image) {
        tracing::warn!(path = %image.display(), %error, "Cannot delete the macOS download");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
