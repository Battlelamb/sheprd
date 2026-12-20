//! Where this user's files and tools live, for an app started from the
//! desktop rather than a shell: the home directory, the configuration root,
//! Sheprd's state directory, and a `PATH` with the directories a GUI launch
//! leaves out.
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// Directory name under [`config_root`] for Sheprd's own configuration.
pub const CONFIG_DIR_NAME: &str = "sheprd";
/// Legacy directory name under [`config_root`] shared with upstream Herdr.
pub const LEGACY_CONFIG_DIR_NAME: &str = "herdr";

// Probing Linuxbrew on macOS triggers /home's automounter and directory lookups.
pub const HOMEBREW_DIRS: &[&str] = if cfg!(target_os = "linux") {
    &[
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/home/linuxbrew/.linuxbrew/bin",
    ]
} else if cfg!(unix) {
    &["/opt/homebrew/bin", "/usr/local/bin"]
} else {
    &[]
};

/// Why the configuration root is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    #[error("HOME is not set")]
    MissingHome,
    #[error("XDG_CONFIG_HOME must be an absolute path")]
    RelativeConfigRoot,
}

/// Where configuration lives: `XDG_CONFIG_HOME` (also as the login shell
/// sets it, see [`crate::local_var`]), else `%APPDATA%` on Windows, else
/// `~/.config`. Sheprd's own files live under `sheprd`; Herdr's own files
/// stay under `herdr`.
pub fn config_root() -> Result<PathBuf, PathError> {
    match crate::local_var("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err(PathError::RelativeConfigRoot);
            }
            Ok(path)
        }
        None => {
            #[cfg(windows)]
            if let Some(roaming) = std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
                return Ok(PathBuf::from(roaming));
            }
            let home = home_dir().ok_or(PathError::MissingHome)?;
            #[cfg(windows)]
            return Ok(home.join("AppData").join("Roaming"));
            #[cfg(not(windows))]
            Ok(home.join(".config"))
        }
    }
}

/// Sheprd's own configuration directory (`<config_root>/sheprd`).
pub fn config_dir() -> Result<PathBuf, PathError> {
    Ok(config_root()?.join(CONFIG_DIR_NAME))
}

/// Legacy configuration directory (`<config_root>/herdr`) shared with Herdr.
pub fn legacy_config_dir() -> Result<PathBuf, PathError> {
    Ok(config_root()?.join(LEGACY_CONFIG_DIR_NAME))
}

/// When `dir` is `<root>/sheprd`, returns its sibling `<root>/herdr`.
pub fn legacy_config_dir_for(dir: &Path) -> Option<PathBuf> {
    if dir.file_name() == Some(OsStr::new(CONFIG_DIR_NAME)) {
        return dir.parent().map(|root| root.join(LEGACY_CONFIG_DIR_NAME));
    }
    None
}

/// This user's home directory: `HOME`, or `USERPROFILE` on Windows. None
/// when neither is set to something non-empty.
pub fn home_dir() -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).filter(|value: &OsString| !value.is_empty());
    variable("HOME")
        .or_else(|| {
            if cfg!(windows) {
                variable("USERPROFILE")
            } else {
                None
            }
        })
        .map(PathBuf::from)
}

/// Sheprd's own state directory, shared by its preferences, logs, and
/// saved devices.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_with(|name| std::env::var_os(name))
}

fn state_dir_with(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    state_root_with(var).map(|root| sheprd_chat_protocol::state_layout::APP.resolve(&root))
}

/// Where this user's programs keep their state, Sheprd's and others'.
pub(crate) fn state_root() -> Option<PathBuf> {
    state_root_with(|name| std::env::var_os(name))
}

fn state_root_with(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    var("XDG_STATE_HOME").map(PathBuf::from).or_else(|| {
        // Existing Windows installations with HOME already store preferences
        // here. Keep selecting the same directory after an upgrade.
        if let Some(home) = var("HOME") {
            return Some(PathBuf::from(home).join(".local").join("state"));
        }
        #[cfg(windows)]
        {
            if let Some(local) = var("LOCALAPPDATA") {
                return Some(PathBuf::from(local));
            }
            if let Some(profile) = var("USERPROFILE") {
                return Some(PathBuf::from(profile).join("AppData").join("Local"));
            }
        }
        None
    })
}

/// GUI launches omit directories commonly used by user-installed tools.
pub fn local_path() -> OsString {
    let mut dirs = Vec::new();
    if let Some(home) = home_dir() {
        dirs.extend(
            [".local/bin", ".cargo/bin", ".bun/bin", ".npm-global/bin"].map(|dir| home.join(dir)),
        );
    }
    dirs.extend(HOMEBREW_DIRS.iter().copied().map(PathBuf::from));
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    dirs.extend(std::env::split_paths(&inherited));
    // launchd's `PATH` stops at `/usr/bin:/bin`; system tools such as `lsof`,
    // which the Tailscale CLI runs on macOS, live in the `sbin` directories.
    if cfg!(unix) {
        for system in ["/usr/sbin", "/sbin"].map(PathBuf::from) {
            if !dirs.contains(&system) {
                dirs.push(system);
            }
        }
    }
    std::env::join_paths(dirs).unwrap_or(inherited)
}

#[cfg(all(test, unix))]
mod tests;

/// The daemon's own config file, resolved exactly as herdr resolves it. Every
/// reader of those settings, the app and `sheprd-notify`, shares this answer.
pub fn herdr_config_path(get: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    if let Some(path) = get("HERDR_CONFIG_PATH") {
        return path.into();
    }
    let root = get("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            #[cfg(windows)]
            {
                if let Some(root) = get("APPDATA") {
                    return PathBuf::from(root);
                }
                get("HOME")
                    .or_else(|| get("USERPROFILE"))
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData/Roaming"))
                    .unwrap_or_else(std::env::temp_dir)
            }
            #[cfg(not(windows))]
            get("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".config"))
                .unwrap_or_else(std::env::temp_dir)
        });
    // Share production TUI settings even in a debug GUI build or SSH session.
    root.join("herdr/config.toml")
}
