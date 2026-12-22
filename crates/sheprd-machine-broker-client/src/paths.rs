//! Default local socket path resolution for `sheprd-machine-broker`.

use crate::{Error, Result};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Environment variable that overrides the broker socket path.
pub const SOCKET_ENV: &str = "SHEPRD_MACHINE_BROKER_SOCKET";

/// File name of the broker socket inside Sheprd's state directory.
pub const SOCKET_NAME: &str = "machine-broker.sock";

/// File name of the hashed MCP bearer token store inside Sheprd's state directory.
pub const TOKENS_NAME: &str = "machine-broker-tokens.json";

/// File name of the broker's history, beside its token store.
pub const HISTORY_NAME: &str = "machine-broker-history.sqlite3";

/// File name of the person's broker settings, beside its token store.
pub const SETTINGS_NAME: &str = "machine-broker-settings.json";

/// Resolves the default state directory for this user's machine broker.
pub fn default_state_dir() -> Result<PathBuf> {
    default_state_dir_with(|name| std::env::var_os(name))
}

/// Resolves the default socket path for this user's machine broker:
/// `SHEPRD_MACHINE_BROKER_SOCKET`, else `<state_dir>/machine-broker.sock`
/// matching Sheprd's state directory (`$XDG_STATE_HOME/sheprd/app` or
/// `$HOME/.local/state/sheprd/app`, or `herdr/gpui` there while the state
/// has not moved).
pub fn default_socket_path() -> Result<PathBuf> {
    default_socket_path_with(|name| std::env::var_os(name))
}

/// Resolves the default hashed MCP bearer token store path.
pub fn default_tokens_path() -> Result<PathBuf> {
    Ok(tokens_path_in(&default_state_dir()?))
}

/// Socket path inside an explicit Sheprd state directory.
pub fn socket_path_in(state_dir: &Path) -> PathBuf {
    state_dir.join(SOCKET_NAME)
}

/// Token store path inside an explicit Sheprd state directory.
pub fn tokens_path_in(state_dir: &Path) -> PathBuf {
    state_dir.join(TOKENS_NAME)
}

fn default_state_dir_with(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    let root = var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local").join("state")));
    let root = root.ok_or(Error::NoStateDir)?;
    // As `sheprd_chat_protocol::state_layout::APP` resolves it, which this
    // crate, also built outside this workspace, does not depend on.
    let current = root.join("sheprd").join("app");
    let legacy = root.join("herdr").join("gpui");
    Ok(if !current.is_dir() && legacy.is_dir() {
        legacy
    } else {
        current
    })
}

fn default_socket_path_with(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    if let Some(explicit) = var(SOCKET_ENV).filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(explicit));
    }
    Ok(socket_path_in(&default_state_dir_with(var)?))
}

#[cfg(test)]
mod tests;
