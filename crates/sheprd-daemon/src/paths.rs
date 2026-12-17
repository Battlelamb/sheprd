//! Private state directory layout for `sheprd-acp daemon`.
//!
//! Layout under the daemon state directory (`$XDG_STATE_HOME/sheprd/daemon` or
//! `~/.local/state/sheprd/daemon` on Unix, `%LOCALAPPDATA%\sheprd\daemon` on
//! Windows):
//!
//! - `state.db` (+ `-wal` / `-shm`): SQLite WAL database
//! - `daemon.sock` (Unix) / `\\.\pipe\sheprd-daemon-<sid>-<root_hash>` (Windows):
//!   control endpoint
//! - `daemon.lock`: single-instance exclusive lock file
//! - `daemon.json`: runtime daemon info (PID, version, boot ID)
//! - `ptys/<terminal_id>.sock` or `ptys/@<hash>.sock` (Unix) /
//!   `\\.\pipe\sheprd-pty-<sid>-<root_hash>-<terminal_id>` (Windows)
//! - `scrollback/<terminal_id>/{a.log,b.log}`: bounded raw-byte ring logs

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sheprd_backend::TerminalId;

use crate::{Error, Result, boot::BootId};

/// Maximum byte length of a terminal ID when used as a directory or pipe
/// component.
pub const MAX_PATH_ID_LEN: usize = 64;

/// Maximum Unix domain socket path length in bytes (excluding trailing NUL).
/// Chosen to satisfy both macOS/BSD (`sun_path` = 104 bytes) and Linux
/// (`sun_path` = 108 bytes).
pub const MAX_UNIX_SOCKET_PATH_BYTES: usize = 103;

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

    pub fn daemon_socket_path(&self) -> Result<PathBuf> {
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

/// Control endpoint address for the daemon:
/// - Unix: `<root>/daemon.sock` (checked against [`MAX_UNIX_SOCKET_PATH_BYTES`]).
/// - Windows: `\\.\pipe\sheprd-daemon-<user_sid>-<root_hash>` so separate
///   Windows users and isolated state roots never collide on one pipe name.
pub fn daemon_socket_path(root: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let sid = sheprd_client::private_endpoint::user_sid()?;
        Ok(daemon_socket_path_windows(root, &sid))
    }
    #[cfg(not(windows))]
    {
        daemon_socket_path_unix(root)
    }
}

pub fn daemon_socket_path_unix(root: &Path) -> Result<PathBuf> {
    let path = root.join("daemon.sock");
    check_unix_socket_len(&path)?;
    Ok(path)
}

pub fn daemon_socket_path_windows(root: &Path, user_sid: &str) -> PathBuf {
    let root_hash = windows_root_hash(root);
    PathBuf::from(format!(r"\\.\pipe\sheprd-daemon-{user_sid}-{root_hash}"))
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

/// Endpoint address for a detached PTY holder:
/// - Unix: `<root>/ptys/<id>.sock`, automatically falling back to a stable,
///   collision-free compact filename `<root>/ptys/@<24-hex>.sock` whenever the
///   full path would exceed [`MAX_UNIX_SOCKET_PATH_BYTES`].
/// - Windows: `\\.\pipe\sheprd-pty-<user_sid>-<root_hash>-<id>`.
pub fn pty_socket_path(root: &Path, terminal_id: &TerminalId) -> Result<PathBuf> {
    let safe_id = validate_path_id(terminal_id.as_str())?;
    #[cfg(windows)]
    {
        let sid = sheprd_client::private_endpoint::user_sid()?;
        Ok(pty_socket_path_windows(root, &sid, safe_id))
    }
    #[cfg(not(windows))]
    {
        pty_socket_path_unix(root, safe_id)
    }
}

pub fn pty_socket_path_unix(root: &Path, safe_terminal_id: &str) -> Result<PathBuf> {
    let safe_id = validate_path_id(safe_terminal_id)?;
    let ptys = ptys_dir(root);
    let direct = ptys.join(format!("{safe_id}.sock"));
    if unix_path_byte_len(&direct) <= MAX_UNIX_SOCKET_PATH_BYTES {
        return Ok(direct);
    }
    // `@` is disallowed by `validate_path_id`, so hashed names are disjoint
    // from direct terminal IDs and keep total socket paths within sun_path.
    let digest = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, safe_id.as_bytes());
    let hex = digest.simple().to_string();
    let short = hex.get(..24).unwrap_or(&hex);
    let compact = ptys.join(format!("@{short}.sock"));
    check_unix_socket_len(&compact)?;
    Ok(compact)
}

pub fn pty_socket_path_windows(root: &Path, user_sid: &str, safe_terminal_id: &str) -> PathBuf {
    let root_hash = windows_root_hash(root);
    PathBuf::from(format!(
        r"\\.\pipe\sheprd-pty-{user_sid}-{root_hash}-{safe_terminal_id}"
    ))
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

fn unix_path_byte_len(path: &Path) -> usize {
    path.as_os_str().as_encoded_bytes().len()
}

fn check_unix_socket_len(path: &Path) -> Result<()> {
    let len = unix_path_byte_len(path);
    if len > MAX_UNIX_SOCKET_PATH_BYTES {
        return Err(Error::SocketPathTooLong {
            path: path.to_owned(),
            len,
            max: MAX_UNIX_SOCKET_PATH_BYTES,
        });
    }
    Ok(())
}

/// Stable 64-bit FNV-1a digest of a Windows state root path, resolved to one
/// canonical absolute form so relative paths (`.\state`), absolute paths,
/// `\\?\` verbatim prefixes, 8.3 short names, slash styles, and case variants
/// all produce the exact same named-pipe identity.
fn windows_root_hash(root: &Path) -> String {
    let normalized = resolve_windows_root_key(root);
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn resolve_windows_root_key(root: &Path) -> String {
    // On non-Windows hosts, synthetic Windows paths in unit tests (e.g.
    // `C:\Users\alice\...` or `\\server\share\...`) are already absolute
    // Windows paths and must not be anchored to the Unix working directory.
    #[cfg(not(windows))]
    {
        let raw = root.to_string_lossy();
        if is_windows_absolute_str(&raw) {
            return normalize_windows_root_key_with(&raw, None);
        }
    }

    let resolved = resolve_filesystem_root(root);
    normalize_windows_root_key_with(&resolved.to_string_lossy(), None)
}

fn resolve_filesystem_root(root: &Path) -> PathBuf {
    let abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let cleaned = lexical_clean_path(&abs);
    canonicalize_deepest_ancestor(&cleaned)
}

fn lexical_clean_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn canonicalize_deepest_ancestor(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut tail = Vec::new();
    loop {
        if let Ok(canonical) = fs::canonicalize(existing) {
            let mut resolved = canonical;
            for component in tail.into_iter().rev() {
                resolved.push(component);
            }
            return resolved;
        }
        let Some(name) = existing.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        match existing.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => existing = parent,
            _ => return path.to_path_buf(),
        }
    }
}

fn is_windows_absolute_str(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && matches!((bytes[0], bytes[1]), (b'\\', b'\\') | (b'/', b'/')) {
        return true;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    if lower.starts_with(r"\\?\unc\") {
        format!(r"\\{}", &path[8..])
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

/// Pure cross-platform normalizer converting Windows path spellings (including
/// relative paths anchored to `cwd`, drive-root relative paths, UNC paths,
/// `\\?\` verbatim prefixes, `.`/`..`, slash styles, and ASCII case) into one
/// canonical lowercase backslash key.
fn normalize_windows_root_key_with(raw: &str, cwd: Option<&str>) -> String {
    let raw_bs = strip_windows_verbatim_prefix(&raw.replace('/', r"\"));
    let anchored = if let Some(cwd_raw) = cwd {
        let cwd_bs = strip_windows_verbatim_prefix(&cwd_raw.replace('/', r"\"));
        let bytes = raw_bs.as_bytes();
        if is_windows_absolute_str(&raw_bs) {
            raw_bs
        } else if raw_bs.starts_with('\\') {
            // Drive-root relative (`\state`): inherit drive prefix from `cwd` if present.
            let cwd_bytes = cwd_bs.as_bytes();
            if cwd_bytes.len() >= 2 && cwd_bytes[0].is_ascii_alphabetic() && cwd_bytes[1] == b':' {
                format!("{}{}", &cwd_bs[..2], raw_bs)
            } else {
                raw_bs
            }
        } else if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            // Drive-relative (`C:state`): anchor to `cwd` if on the same drive.
            let cwd_bytes = cwd_bs.as_bytes();
            if cwd_bytes.len() >= 2
                && cwd_bytes[0].eq_ignore_ascii_case(&bytes[0])
                && cwd_bytes[1] == b':'
            {
                format!("{}\\{}", cwd_bs.trim_end_matches('\\'), &raw_bs[2..])
            } else {
                raw_bs
            }
        } else {
            format!("{}\\{}", cwd_bs.trim_end_matches('\\'), raw_bs)
        }
    } else {
        raw_bs
    };

    let lower = anchored.to_ascii_lowercase();
    let (prefix, rest) = if let Some(unc) = lower.strip_prefix(r"\\") {
        let mut parts = unc.split('\\').filter(|s| !s.is_empty());
        match (parts.next(), parts.next()) {
            (Some(server), Some(share)) => {
                let tail: Vec<&str> = parts.collect();
                (format!(r"\\{server}\{share}"), tail)
            }
            _ => (r"\\".to_owned(), Vec::new()),
        }
    } else if lower.len() >= 2
        && lower.as_bytes()[0].is_ascii_alphabetic()
        && lower.as_bytes()[1] == b':'
    {
        let tail = lower[2..].split('\\').filter(|s| !s.is_empty()).collect();
        (lower[..2].to_owned(), tail)
    } else if let Some(rooted) = lower.strip_prefix('\\') {
        let tail = rooted.split('\\').filter(|s| !s.is_empty()).collect();
        (r"\".to_owned(), tail)
    } else {
        let tail = lower.split('\\').filter(|s| !s.is_empty()).collect();
        (String::new(), tail)
    };

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest {
        match seg {
            "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }

    if prefix == r"\" {
        if stack.is_empty() {
            r"\".to_owned()
        } else {
            format!(r"\{}", stack.join(r"\"))
        }
    } else if prefix.is_empty() {
        stack.join(r"\")
    } else if stack.is_empty() {
        if prefix.len() == 2 && prefix.ends_with(':') {
            format!(r"{prefix}\")
        } else {
            prefix
        }
    } else {
        format!(r"{prefix}\{}", stack.join(r"\"))
    }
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
