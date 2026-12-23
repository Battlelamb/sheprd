//! What only this app decides, kept apart from the broker's settings: a small
//! file beside them, and the launch agent that opens the app at login.

use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// File name of the app's own choices, beside the broker's settings.
pub const PREFS_NAME: &str = "vm-app.json";
/// The app's bundle identifier, which macOS lists the login item under.
const BUNDLE: &str = "so.pen.sheprd.vm-menubar";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Notify when an agent asks for the person.
    pub notify: bool,
    /// Take the system-wide shortcut that disconnects every agent.
    pub shortcut: bool,
    /// Listen for agents on this Mac that hold a key.
    pub connections: bool,
    /// Disconnecting everyone could not remove their keys. Kept through a
    /// restart, as nothing may listen for agents until they are removed.
    pub keys_left: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            notify: true,
            // One more app holding a shortcut is the person's choice.
            shortcut: false,
            connections: true,
            keys_left: false,
        }
    }
}

/// One of them, changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pref {
    Notify(bool),
    Shortcut(bool),
    Connections(bool),
}

impl Prefs {
    #[must_use]
    pub fn with(mut self, pref: Pref) -> Self {
        match pref {
            Pref::Notify(on) => self.notify = on,
            Pref::Shortcut(on) => self.shortcut = on,
            Pref::Connections(on) => self.connections = on,
        }
        self
    }

    /// The choices in the file at `path`, or the usual ones without it.
    pub fn load(path: &Path) -> Self {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(path = %path.display(), %error, "Cannot read the app's choices");
                }
                return Self::default();
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "Cannot read the app's choices");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        replace(path, &serde_json::to_vec_pretty(self)?)
    }
}

/// Puts `bytes` at `path`, whole or not at all.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let staged = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&staged, bytes)?;
    fs::rename(&staged, path).inspect_err(|_| {
        let _ = fs::remove_file(&staged);
    })
}

/// The launch agent that opens this app at login. launchd reads the file when
/// the person logs in, so writing or deleting it is all there is to do, and
/// neither touches the copy that runs now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginItem {
    file: PathBuf,
    program: PathBuf,
}

impl LoginItem {
    /// For the app whose program is `program`, in the home folder `home`.
    pub fn new(home: &Path, program: &Path) -> Self {
        Self {
            file: home.join(format!("Library/LaunchAgents/{BUNDLE}.plist")),
            program: program.to_owned(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.file.is_file()
    }

    pub fn set(&self, on: bool) -> io::Result<()> {
        if on {
            return replace(&self.file, self.definition().as_bytes());
        }
        match fs::remove_file(&self.file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Points it at this copy of the app, if the app has moved since.
    pub fn follow(&self) -> io::Result<()> {
        let stale =
            fs::read_to_string(&self.file).is_ok_and(|current| current != self.definition());
        if stale { self.set(true) } else { Ok(()) }
    }

    fn definition(&self) -> String {
        let program = self
            .program
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{BUNDLE}</string>
  <key>AssociatedBundleIdentifiers</key><string>{BUNDLE}</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>--background</string></array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
</dict>
</plist>
"#
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_kept_and_a_broken_file_means_the_usual_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/vm-app.json");
        assert_eq!(Prefs::load(&path), Prefs::default());
        let chosen = Prefs::default()
            .with(Pref::Notify(false))
            .with(Pref::Shortcut(true));
        chosen.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), chosen);
        fs::write(&path, "{").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        fs::write(&path, r#"{"connections":false}"#).unwrap();
        assert!(!Prefs::load(&path).connections && Prefs::load(&path).notify);
    }

    #[test]
    fn the_login_item_opens_this_copy_without_its_window() {
        let home = tempfile::tempdir().unwrap();
        let old = LoginItem::new(home.path(), Path::new("/Old/A & B.app/vm"));
        assert!(!old.is_on());
        // Nothing to follow while it is off.
        old.follow().unwrap();
        assert!(!old.is_on());
        old.set(true).unwrap();
        let text = fs::read_to_string(&old.file).unwrap();
        assert!(text.contains("<string>/Old/A &amp; B.app/vm</string><string>--background<"));

        let moved = LoginItem::new(home.path(), Path::new("/Applications/vm"));
        moved.follow().unwrap();
        assert!(
            fs::read_to_string(&old.file)
                .unwrap()
                .contains("/Applications/vm")
        );
        moved.set(false).unwrap();
        moved.set(false).unwrap();
        assert!(!old.is_on());
    }
}
