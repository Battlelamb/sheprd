//! Where Sheprd's own state lives under the user's state root
//! (`$XDG_STATE_HOME` or `~/.local/state`): in `sheprd/`, and in `herdr/`,
//! which belongs to Herdr, on a computer whose state has not moved yet.
//!
//! Every program resolves these folders through [`Folder::resolve`]. One
//! that made the new folder itself while the old one still held the state
//! would hide everything in it.

use std::path::{Path, PathBuf};

/// Sheprd's own name under the state root.
pub const STATE_DIR_NAME: &str = "sheprd";
/// Herdr's, which Sheprd's folders used to share.
pub const LEGACY_STATE_DIR_NAME: &str = "herdr";

/// One folder of Sheprd's state, and the one that held it before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Folder {
    name: &'static str,
    legacy_name: &'static str,
}

/// The app's, whichever of its windows shows it: preferences, traces,
/// machines, logs, and the phone daemon.
pub const APP: Folder = Folder {
    name: "app",
    legacy_name: "gpui",
};

/// The chats': sockets, threads, and restore records. Not `sheprd/acp`,
/// which the Luau window keeps its own files in.
pub const CHATS: Folder = Folder {
    name: "chats",
    legacy_name: "acp",
};

impl Folder {
    pub fn current(self, root: &Path) -> PathBuf {
        root.join(STATE_DIR_NAME).join(self.name)
    }

    pub fn legacy(self, root: &Path) -> PathBuf {
        root.join(LEGACY_STATE_DIR_NAME).join(self.legacy_name)
    }

    /// The folder to use: the old one only while it alone exists.
    pub fn resolve(self, root: &Path) -> PathBuf {
        let current = self.current(root);
        if current.is_dir() {
            return current;
        }
        let legacy = self.legacy(root);
        if legacy.is_dir() { legacy } else { current }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_new_computer_uses_sheprds_folder() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            APP.resolve(root.path()),
            root.path().join("sheprd").join("app")
        );
        assert_eq!(
            CHATS.resolve(root.path()),
            root.path().join("sheprd").join("chats")
        );
    }

    #[test]
    fn state_that_has_not_moved_is_still_found() {
        let root = tempfile::tempdir().unwrap();
        for folder in [APP, CHATS] {
            let legacy = folder.legacy(root.path());
            fs::create_dir_all(&legacy).unwrap();
            assert_eq!(folder.resolve(root.path()), legacy);
            let current = folder.current(root.path());
            fs::create_dir_all(&current).unwrap();
            assert_eq!(folder.resolve(root.path()), current);
        }
    }
}
