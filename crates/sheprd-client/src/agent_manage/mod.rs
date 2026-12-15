//! Shared host-side ACP coding agent discovery, installation, passive auth
//! checks, and headless sign-in (`AuthRunner`).
//!
//! Shared by `sheprd-acp` (in-chat auth), `sheprd-remote-control` (remote
//! `/api/v2/agents` API for phones and desktops), and `sheprd-gpui` (Settings >
//! Agents on local and SSH/remote hosts).

pub mod auth;
mod error;
pub mod install;
pub mod update;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

pub use error::{Error, Result};

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// Directories where coding agents commonly install binaries besides `PATH`,
/// searched after `PATH`.
const USER_DIRS: [&str; 8] = [
    ".local/bin",
    ".cargo/bin",
    ".bun/bin",
    ".npm-global/bin",
    ".opencode/bin",
    ".volta/bin",
    ".local/share/mise/shims",
    ".asdf/shims",
];

#[cfg(unix)]
const SYSTEM_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
#[cfg(not(unix))]
const SYSTEM_DIRS: [&str; 0] = [];

/// Builds a `PATH`-style search string combining `path`, standard user install
/// directories under `home`, and system package-manager directories.
pub fn search_path(path: Option<&OsStr>, home: Option<&Path>) -> OsString {
    let mut dirs: Vec<PathBuf> = path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    dirs.extend(
        home.into_iter()
            .flat_map(|home| USER_DIRS.iter().map(|dir| home.join(dir))),
    );
    dirs.extend(SYSTEM_DIRS.iter().map(PathBuf::from));
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Locates an executable named `program` in a `PATH`-style list of directories.
pub fn find_program(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let path = path?;
    std::env::split_paths(path).find_map(|dir| executable(&dir, program))
}

#[cfg(unix)]
fn executable(dir: &Path, program: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let candidate = dir.join(program);
    let meta = std::fs::metadata(&candidate).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
}

#[cfg(windows)]
fn executable(dir: &Path, program: &str) -> Option<PathBuf> {
    // Prefer native Windows executables and batch shims (`.exe`, `.cmd`, `.bat`)
    // before extensionless files, because npm installs an extensionless POSIX
    // shell script alongside `.cmd` that `CreateProcessW` cannot execute.
    for ext in [".exe", ".cmd", ".bat", ""] {
        let candidate = dir.join(format!("{program}{ext}"));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
