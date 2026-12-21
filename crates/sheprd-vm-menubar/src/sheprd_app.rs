//! Handing macOS machines to Sheprd.app: Apple's installer runs inside the
//! app, so the menu bar asks it, through its `sheprd` command, to offer a new
//! machine in Settings > Virtual Machines.

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

/// How long Sheprd gets to start before the request is sent again.
const LAUNCH_WAIT: Duration = Duration::from_secs(4);
/// Where Sheprd is installed when the menu bar does not run from inside it.
const INSTALLED_APP: &str = "/Applications/Sheprd.app";

/// The Sheprd.app this menu bar can ask, and its command line tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheprdApp {
    pub app: PathBuf,
    pub cli: PathBuf,
}

impl SheprdApp {
    /// The Sheprd.app enclosing `exe` (bundled under
    /// `Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/`),
    /// else the one installed in `/Applications`.
    pub fn find(exe: &Path) -> Option<Self> {
        let enclosing = exe.ancestors().nth(5).and_then(Path::parent);
        enclosing
            .and_then(Self::at)
            .or_else(|| Self::at(Path::new(INSTALLED_APP)))
    }

    fn at(app: &Path) -> Option<Self> {
        let cli = app.join("Contents/MacOS/sheprd");
        (app.extension().is_some_and(|ext| ext == "app") && cli.is_file()).then(|| Self {
            app: app.to_owned(),
            cli,
        })
    }

    /// Asks Sheprd to offer a new machine, opening it first if it does not
    /// answer. Blocks for a few seconds at most.
    pub fn offer_new_machine(&self) -> Result<(), String> {
        if self.ask().is_ok() {
            return Ok(());
        }
        let opened = command(Path::new("/usr/bin/open"))
            .arg(&self.app)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| format!("could not open Sheprd: {error}"))?;
        if !opened.success() {
            return Err("could not open Sheprd".to_owned());
        }
        thread::sleep(LAUNCH_WAIT);
        self.ask()
    }

    fn ask(&self) -> Result<(), String> {
        let output = command(&self.cli)
            .args(["machine", "new"])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("could not run sheprd: {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(if reason.is_empty() {
            "Sheprd did not answer".to_owned()
        } else {
            reason
        })
    }
}

/// A child process. Sheprd.app and `open` exist only on macOS, where no
/// console window can appear, so `sheprd_client::new_command` is not needed.
#[allow(clippy::disallowed_methods)]
fn command(program: &Path) -> Command {
    Command::new(program)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_the_sheprd_app_enclosing_the_bundled_menu_bar() {
        let root = tempfile::tempdir().expect("tempdir");
        let app = root.path().join("Sheprd.app");
        let cli = app.join("Contents/MacOS/sheprd");
        let menubar =
            app.join("Contents/Helpers/SheprdVMMenuBar.app/Contents/MacOS/sheprd-vm-menubar");
        fs::create_dir_all(cli.parent().expect("parent")).expect("mkdir");
        fs::create_dir_all(menubar.parent().expect("parent")).expect("mkdir");
        fs::write(&cli, b"stub").expect("write");
        assert_eq!(
            SheprdApp::find(&menubar),
            Some(SheprdApp {
                app: app.clone(),
                cli
            })
        );
    }

    #[test]
    fn a_folder_without_the_sheprd_tool_is_not_sheprd() {
        let root = tempfile::tempdir().expect("tempdir");
        let app = root.path().join("Sheprd.app");
        fs::create_dir_all(app.join("Contents/MacOS")).expect("mkdir");
        assert_eq!(SheprdApp::at(&app), None);
    }
}
