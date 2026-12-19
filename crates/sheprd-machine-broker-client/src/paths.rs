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

/// Resolves the default socket path for this user's machine broker:
/// `SHEPRD_MACHINE_BROKER_SOCKET`, else `<state_dir>/machine-broker.sock`
/// matching Sheprd's state directory (`$XDG_STATE_HOME/herdr/gpui` or
/// `$HOME/.local/state/herdr/gpui`).
pub fn default_socket_path() -> Result<PathBuf> {
    default_socket_path_with(|name| std::env::var_os(name))
}

/// Socket path inside an explicit Sheprd state directory.
pub fn socket_path_in(state_dir: &Path) -> PathBuf {
    state_dir.join(SOCKET_NAME)
}

fn default_socket_path_with(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    if let Some(explicit) = var(SOCKET_ENV) {
        return Ok(PathBuf::from(explicit));
    }
    let root = var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local").join("state")));
    let state = root.ok_or(Error::NoStateDir)?.join("herdr").join("gpui");
    Ok(socket_path_in(&state))
}

#[cfg(test)]
mod tests;
