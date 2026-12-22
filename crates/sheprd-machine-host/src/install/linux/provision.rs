//! Making a Linux desktop machine from start to end on the calling thread:
//! download the pinned image, check its digest, stage the machine, and
//! publish it. Sheprd and the machine broker both drive it from a worker
//! thread and read its progress from the [`Counter`] and the stage callback.

use super::{StageRequest, download_filename, find, prepare_in, publish_in};
use crate::{
    Limits, Name, Result,
    configuration::new_identity_for,
    install::{
        Error,
        download::{self, Counter},
        downloads, forget_other_downloads,
    },
    metadata::{BootMetadata, GuestOs},
    store,
};
use std::{
    fs::{self, File, TryLockError},
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

/// The file whose lock one Linux install holds, in the downloads folder.
const LOCK: &str = ".linux-install.lock";

pub use crate::progress::Stage;

/// Makes Linux machine `name` from catalog image `image_id` in the machine
/// store, returning its folder. Blocks until done; set `counter.cancel` to
/// stop it, which leaves no machine and keeps the download for another try.
pub fn provision(
    name: &Name,
    image_id: &str,
    counter: &Counter,
    on_stage: impl FnMut(Stage),
) -> Result<PathBuf> {
    let root = store::root()?;
    provision_in(&root, &downloads()?, name, image_id, counter, on_stage)
}

fn provision_in(
    root: &Path,
    downloads: &Path,
    name: &Name,
    image_id: &str,
    counter: &Counter,
    mut on_stage: impl FnMut(Stage),
) -> Result<PathBuf> {
    let entry = find(image_id)?;
    if root.join(name.as_str()).exists() {
        return Err(crate::Error::Exists(name.clone()));
    }
    cancelled(counter)?;
    // Sheprd and the broker are separate processes sharing the download and
    // the staging folders: one install at a time, across them both.
    let _lock = lock(downloads)?;
    let image = downloads.join(download_filename(entry));
    on_stage(Stage::Downloading);
    forget_other_downloads(&image);
    download::fetch(
        &download::agent(),
        entry.url,
        &image,
        download::LINUX_INSTALL_ROOM,
        counter,
    )?;
    cancelled(counter)?;
    on_stage(Stage::Verifying);
    download::verify_sha256(&image, entry.sha256, &counter.cancel)?;
    cancelled(counter)?;
    on_stage(Stage::Preparing);
    let boot = boot();
    let identity = new_identity_for(&boot);
    let limits = Limits::host_for_guest(GuestOs::Linux);
    let request = StageRequest {
        root,
        name,
        entry,
        qcow2_path: &image,
        identity: &identity,
        limits: &limits,
    };
    let staging = prepare_in(&request, create_efi, &counter.cancel)?;
    cancelled(counter)?;
    publish_in(staging, root, name)
}

/// Takes the install lock in `downloads`, held until the file is dropped;
/// the system releases it if the process dies.
fn lock(downloads: &Path) -> Result<File> {
    fs::create_dir_all(downloads).map_err(|source| download::file_error(downloads, source))?;
    let path = downloads.join(LOCK);
    let file = File::create(&path).map_err(|source| download::file_error(&path, source))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::AnotherInstall.into()),
        Err(TryLockError::Error(source)) => Err(download::file_error(&path, source).into()),
    }
}

fn cancelled(counter: &Counter) -> Result<()> {
    match counter.cancel.load(Ordering::Relaxed) {
        true => Err(Error::Cancelled.into()),
        false => Ok(()),
    }
}

#[cfg(target_os = "macos")]
fn boot() -> BootMetadata {
    BootMetadata::AppleLinuxEfi {
        serial_console: false,
    }
}

#[cfg(target_os = "linux")]
fn boot() -> BootMetadata {
    use crate::metadata::{AgentTransport, KvmProfile};
    BootMetadata::LinuxKvm {
        profile: KvmProfile::LinuxDesktop,
        serial_console: false,
        tpm: false,
        secure_boot: false,
        agent_transport: AgentTransport::VirtioSerial,
    }
}

#[cfg(target_os = "macos")]
fn create_efi(path: &Path) -> Result<()> {
    crate::backend::apple::create_efi_variable_store(path)
}

#[cfg(target_os = "linux")]
fn create_efi(path: &Path) -> Result<()> {
    crate::backend::kvm::create_efi_vars(path, false)
}

#[cfg(test)]
mod tests;
