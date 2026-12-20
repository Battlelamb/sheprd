//! Moves Sheprd's state from `<state_root>/herdr/` to `<state_root>/sheprd/`.
//!
//! Chats, the phone daemon, SSH connections, and virtual machines outlive the
//! app and keep using the old paths, as do service definitions and older
//! builds. So each folder trades places with a link to its new path in one
//! step: at every moment the old path leads to the state, and open files and
//! sockets stay good. Where that cannot be done (another filesystem, one
//! without the exchange, or Windows) the state stays where it is, and
//! [`Folder::resolve`] keeps finding it there.

use crate::local_path;
use sheprd_chat_protocol::state_layout::{APP, CHATS, Folder};
use std::{io, path::Path};

/// Moves what is still in the old place. Every program that may be the first
/// new one to run on a computer calls it as it starts; once moved, it only
/// looks at two paths.
pub fn migrate_state() {
    // A development build or a test run must not move the state of the app
    // the person uses, only one it was pointed at.
    if cfg!(debug_assertions)
        && std::env::var_os("XDG_STATE_HOME").is_none_or(|root| root.is_empty())
    {
        return;
    }
    let Some(root) = local_path::state_root() else {
        return;
    };
    for folder in [APP, CHATS] {
        match migrate(&root, folder) {
            Ok(true) => tracing::info!(to = %folder.current(&root).display(), "Moved state"),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(%error, from = %folder.legacy(&root).display(), "State stays in its old folder");
            }
        }
    }
}

/// Whether `folder` is a real folder at the old path and nothing took the new
/// one. A link at the old path is ours, or the user's own arrangement.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn waiting(root: &Path, folder: Folder) -> io::Result<bool> {
    match std::fs::symlink_metadata(folder.legacy(root)) {
        Ok(metadata) => Ok(metadata.is_dir() && !folder.current(root).is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn migrate(root: &Path, folder: Folder) -> io::Result<bool> {
    use std::{fs, os::unix::fs::symlink};

    // The link at the old path must lead here from anywhere.
    if !root.is_absolute() || !waiting(root, folder)? {
        return Ok(false);
    }
    let (current, legacy) = (folder.current(root), folder.legacy(root));
    let parent = current.parent().ok_or(io::ErrorKind::InvalidInput)?;
    crate::config_migration::create_config_dir(parent)?;
    // Two exchanges would put the state back, so one program at a time.
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(parent.join(".state-migration.lock"))?;
    lock.lock()?;
    if !waiting(root, folder)? {
        return Ok(false);
    }
    // Until the exchange this link leads to itself, so it is no folder and
    // the old one is still used. One may be left by a run that was killed.
    match symlink(&current, &current) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists
                && fs::read_link(&current).is_ok_and(|target| target == current) => {}
        Err(error) => return Err(error),
    }
    if let Err(error) = crate::filesystem::exchange(&legacy, &current) {
        fs::remove_file(&current)?;
        return Err(error);
    }
    Ok(true)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn migrate(_: &Path, _: Folder) -> io::Result<bool> {
    Ok(false)
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests;
