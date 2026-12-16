//! Private state directory layout for `sheprd-acp daemon`.
//!
//! Layout under the daemon state directory (`$XDG_STATE_HOME/sheprd/daemon` or
//! `~/.local/state/sheprd/daemon` on Unix, `%LOCALAPPDATA%\sheprd\daemon` on
//! Windows):
//!
//! - `state.db` (+ `-wal` / `-shm`): SQLite WAL database
//! - `daemon.sock` (Unix) / `\\.\pipe\sheprd-daemon` (Windows): control endpoint
//! - `daemon.lock`: single-instance exclusive lock file
//! - `daemon.json`: runtime daemon info (PID, version, boot ID)
//! - `ptys/<terminal_id>.sock` (Unix) / `\\.\pipe\sheprd-pty-<id>` (Windows)
//! - `scrollback/<terminal_id>/{a.log,b.log}`: bounded raw-byte ring logs

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sheprd_backend::TerminalId;

use crate::{Error, Result, boot::BootId};

/// Maximum byte length of a terminal ID when used as a socket/directory path
/// segment (kept conservative so Unix domain socket paths stay well within
/// `sun_path` limits).
pub const MAX_PATH_ID_LEN: usize = 64;

/// Runtime metadata persisted in `daemon.json` while a daemon holds `daemon.lock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonInfo {
    pub boot_id: BootId,
    pub pid: u32,
    pub protocol_revision: u32,
    pub protocol_version: u32,
    pub started_at: i64,
    pub version: String,
}

/// Resolved paths anchored at one daemon state directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonPaths {
    root: PathBuf,
}

impl DaemonPaths {
    /// Constructs a layout anchored at the user's default [`daemon_dir`].
    pub fn discover() -> Result<Self> {
        Ok(Self::from_root(daemon_dir()?))
    }

    /// Constructs a layout anchored at `root` (useful for isolated sandboxes and tests).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Creates the root directory and private subdirectories (`ptys/`, `scrollback/`).
    pub fn ensure_layout(&self) -> Result<()> {
        ensure_private_dir(&self.root)?;
        ensure_private_dir(&self.ptys_dir())?;
        ensure_private_dir(&self.scrollback_root())?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn db_path(&self) -> PathBuf {
        db_path(&self.root)
    }

    pub fn daemon_socket_path(&self) -> PathBuf {
        daemon_socket_path(&self.root)
    }

    pub fn lock_path(&self) -> PathBuf {
        lock_path(&self.root)
    }

    pub fn info_path(&self) -> PathBuf {
        info_path(&self.root)
    }

    pub fn ptys_dir(&self) -> PathBuf {
        ptys_dir(&self.root)
    }

    pub fn pty_socket_path(&self, terminal_id: &TerminalId) -> Result<PathBuf> {
        pty_socket_path(&self.root, terminal_id)
    }

    pub fn scrollback_root(&self) -> PathBuf {
        scrollback_root(&self.root)
    }

    pub fn scrollback_dir(&self, terminal_id: &TerminalId) -> Result<PathBuf> {
        scrollback_dir(&self.root, terminal_id)
    }
}

/// Returns the user's private daemon state directory for the current platform.
pub fn daemon_dir() -> Result<PathBuf> {
    daemon_dir_with(|name| std::env::var_os(name))
}

/// Resolves the platform daemon state directory using an injected environment
/// lookup (for deterministic tests).
pub fn daemon_dir_with(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    if cfg!(windows) {
        daemon_dir_windows(var)
    } else {
        daemon_dir_unix(var)
    }
}

/// Unix state directory: `$XDG_STATE_HOME/sheprd/daemon`, falling back to
/// `$HOME/.local/state/sheprd/daemon`.
pub fn daemon_dir_unix(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let non_empty = |name| var(name).filter(|value| !value.is_empty());
    let base = non_empty("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| non_empty("HOME").map(|home| PathBuf::from(home).join(".local").join("state")))
        .ok_or(Error::StateDirUnavailable)?;
    Ok(base.join("sheprd").join("daemon"))
}

/// Windows state directory: `%LOCALAPPDATA%\sheprd\daemon`.
pub fn daemon_dir_windows(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let base = var("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or(Error::StateDirUnavailable)?;
    Ok(base.join("sheprd").join("daemon"))
}

/// Path to the daemon's SQLite WAL database (`state.db`).
pub fn db_path(root: &Path) -> PathBuf {
    root.join("state.db")
}

/// Control endpoint address for the daemon: `<root>/daemon.sock` on Unix,
/// `\\.\pipe\sheprd-daemon` on Windows.
pub fn daemon_socket_path(root: &Path) -> PathBuf {
    if cfg!(windows) {
        daemon_socket_path_windows()
    } else {
        daemon_socket_path_unix(root)
    }
}

pub fn daemon_socket_path_unix(root: &Path) -> PathBuf {
    root.join("daemon.sock")
}

pub fn daemon_socket_path_windows() -> PathBuf {
    PathBuf::from(r"\\.\pipe\sheprd-daemon")
}

/// Path to the daemon's single-instance lock file (`daemon.lock`).
pub fn lock_path(root: &Path) -> PathBuf {
    root.join("daemon.lock")
}

/// Path to the daemon's runtime info JSON file (`daemon.json`).
pub fn info_path(root: &Path) -> PathBuf {
    root.join("daemon.json")
}

/// Directory containing detached PTY holder sockets on Unix (`ptys/`).
pub fn ptys_dir(root: &Path) -> PathBuf {
    root.join("ptys")
}

/// Endpoint address for a detached PTY holder: `<root>/ptys/<id>.sock` on Unix,
/// `\\.\pipe\sheprd-pty-<id>` on Windows.
pub fn pty_socket_path(root: &Path, terminal_id: &TerminalId) -> Result<PathBuf> {
    let safe_id = validate_path_id(terminal_id.as_str())?;
    if cfg!(windows) {
        Ok(pty_socket_path_windows(safe_id))
    } else {
        Ok(pty_socket_path_unix(root, safe_id))
    }
}

pub fn pty_socket_path_unix(root: &Path, safe_terminal_id: &str) -> PathBuf {
    ptys_dir(root).join(format!("{safe_terminal_id}.sock"))
}

pub fn pty_socket_path_windows(safe_terminal_id: &str) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\sheprd-pty-{safe_terminal_id}"))
}

/// Parent directory holding per-terminal scrollback ring-log directories.
pub fn scrollback_root(root: &Path) -> PathBuf {
    root.join("scrollback")
}

/// Directory holding rotating scrollback segment files (`a.log`, `b.log`) for
/// `terminal_id`.
pub fn scrollback_dir(root: &Path, terminal_id: &TerminalId) -> Result<PathBuf> {
    let safe_id = validate_path_id(terminal_id.as_str())?;
    Ok(scrollback_root(root).join(safe_id))
}

/// Validates that `id` is a safe single path segment (ASCII alphanumeric, `-`,
/// `_`, `.`, bounded in length, and never `.` or `..`).
pub fn validate_path_id(id: &str) -> Result<&str> {
    if id.is_empty() {
        return Err(Error::InvalidPathComponent {
            value: id.to_owned(),
            reason: "must not be empty",
        });
    }
    if id.len() > MAX_PATH_ID_LEN {
        return Err(Error::InvalidPathComponent {
            value: id.to_owned(),
            reason: "exceeds maximum path component length",
        });
    }
    if matches!(id, "." | "..") {
        return Err(Error::InvalidPathComponent {
            value: id.to_owned(),
            reason: "dot segments are not allowed",
        });
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(Error::InvalidPathComponent {
            value: id.to_owned(),
            reason: "contains disallowed path characters",
        });
    }
    Ok(id)
}

/// Creates `dir` (and any missing parents) with mode `0700` on Unix and checks
/// that `dir` is a real directory owned by the current user and not accessible
/// to group or others.
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    if let Some(parent) = dir.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    match create_directory(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    verify_private_dir(dir)
}

#[cfg(unix)]
fn create_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_directory(path: &Path) -> io::Result<()> {
    fs::create_dir(path)
}

fn verify_private_dir(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() || !is_private_dir_meta(&metadata) {
        return Err(Error::NotPrivateDir {
            path: path.to_owned(),
        });
    }
    Ok(())
}

#[cfg(unix)]
fn is_private_dir_meta(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.uid() == rustix::process::getuid().as_raw() && (metadata.mode() & 0o077) == 0
}

#[cfg(not(unix))]
fn is_private_dir_meta(_: &fs::Metadata) -> bool {
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
