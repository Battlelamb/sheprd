//! The service as a launchd agent of the user. launchd starts it when the
//! app first asks for a machine, and it exits once it has none, so the next
//! start runs the program as it is on disk by then. A service that has
//! machines is never restarted to update it.
//!
//! Everything here runs programs and reaches the disk, so it stays off the
//! main thread.

use crate::{Error, Result};
use sha2::{Digest as _, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

/// The label of the service for Sheprd's usual state folder.
const LABEL: &str = "so.pen.herdr-gpui.vm";
/// The app's bundle identifier, which macOS lists the agent under.
const APP: &str = "so.pen.herdr-gpui";
/// Where the service's own bundle lies in the app's. A program directly in
/// `Contents/MacOS` would count as a second copy of the app.
const PROGRAM: &str = "Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm";
/// How long launchd lets the service save its machines when the user logs
/// out, in seconds. The service gives up a little earlier.
pub const EXIT_TIMEOUT: u64 = 120;
const POLL: Duration = Duration::from_millis(100);
/// launchd may still be taking an old service down.
const LOAD_TRIES: u32 = 20;

/// One user's service, for the machines in one state folder. A Sheprd run
/// with a state folder of its own has a service of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Service {
    label: String,
    definition: PathBuf,
    log: PathBuf,
}

/// The state folder a service is named for: the one it had before the state
/// moved to `sheprd/app`, so the service and its running machines keep their
/// name through the move, whatever the state root.
fn named(state: &Path) -> PathBuf {
    if state.ends_with("sheprd/app")
        && let Some(root) = state.parent().and_then(Path::parent)
    {
        return root.join("herdr").join("gpui");
    }
    state.to_owned()
}

impl Service {
    /// The service for the machines kept in `state`.
    pub fn new(state: &Path) -> Result<Self> {
        let home = std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or(Error::NoHome)?;
        Ok(Self::in_home(&home, state))
    }

    fn in_home(home: &Path, state: &Path) -> Self {
        let name = named(state);
        let label = if name == home.join(".local/state/herdr/gpui") {
            LABEL.to_owned()
        } else {
            let digest = Sha256::digest(name.as_os_str().as_encoded_bytes());
            let short: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
            format!("{LABEL}.{short}")
        };
        Self {
            definition: home
                .join("Library/LaunchAgents")
                .join(format!("{label}.plist")),
            log: state.join("sheprd-vm.log"),
            label,
        }
    }

    /// The name the app connects to.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether it was ever set up, so it may have machines.
    pub fn is_installed(&self) -> bool {
        self.definition.is_file()
    }

    fn contents(&self, program: &Path) -> String {
        let (label, log) = (xml(&self.label), xml(&self.log.to_string_lossy()));
        let program = xml(&program.to_string_lossy());
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>AssociatedBundleIdentifiers</key><string>{APP}</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>serve</string><string>{label}</string></array>
  <key>MachServices</key><dict><key>{label}</key><true/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ExitTimeOut</key><integer>{EXIT_TIMEOUT}</integer>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#
        )
    }

    /// Has launchd know the service as `program`. One that runs is left
    /// alone, whatever program it is: it exits by itself once its machines
    /// are gone.
    pub fn ensure(&self, program: &Path) -> Result<()> {
        if !program.is_file() {
            return Err(Error::NotBundled);
        }
        let contents = self.contents(program);
        let current = fs::read_to_string(&self.definition).is_ok_and(|now| now == contents);
        match self.loaded()? {
            Loaded::Running => return Ok(()),
            Loaded::Idle if current => return Ok(()),
            Loaded::Idle => self.stop()?,
            Loaded::No => {}
        }
        if !current {
            let io = |source| Error::Io {
                path: self.definition.clone(),
                source,
            };
            if let Some(folder) = self.definition.parent() {
                fs::create_dir_all(folder).map_err(io)?;
            }
            fs::write(&self.definition, contents).map_err(io)?;
        }
        self.load()
    }

    fn load(&self) -> Result<()> {
        let definition = self.definition.to_string_lossy();
        let mut tries = 0;
        loop {
            let output = launchctl(&["bootstrap", &domain(), &definition])?;
            tries += 1;
            // Another copy of the app may have loaded it meanwhile.
            if output.status.success() || self.loaded()? != Loaded::No {
                return Ok(());
            }
            if tries == LOAD_TRIES {
                return Err(Error::Command {
                    command: "launchctl bootstrap".to_owned(),
                    stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                });
            }
            thread::sleep(POLL);
        }
    }

    /// Stops the service, which first saves its machines, and waits for it.
    pub fn stop(&self) -> Result<()> {
        // It answers before the service is gone, and fails for one that
        // already is.
        launchctl(&["bootout", &self.target()])?;
        let start = Instant::now();
        while self.loaded()? != Loaded::No {
            if start.elapsed() > Duration::from_secs(EXIT_TIMEOUT + 5) {
                return Err(Error::TimedOut);
            }
            thread::sleep(POLL);
        }
        Ok(())
    }

    fn target(&self) -> String {
        format!("{}/{}", domain(), self.label)
    }

    fn loaded(&self) -> Result<Loaded> {
        let output = launchctl(&["print", &self.target()])?;
        Ok(if output.status.success() {
            Loaded::read(&String::from_utf8_lossy(&output.stdout))
        } else {
            Loaded::No
        })
    }
}

/// Whether launchd knows the service, and whether it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loaded {
    No,
    Idle,
    Running,
}

impl Loaded {
    /// Reads `launchctl print`, whose fields for the service itself are
    /// indented once. Anything but a plain "not running" counts as running,
    /// since a service taken for idle is stopped.
    fn read(print: &str) -> Self {
        let state = print
            .lines()
            .find_map(|line| line.strip_prefix("\tstate = "));
        match state {
            Some("not running") => Self::Idle,
            _ => Self::Running,
        }
    }
}

/// The service's program in the bundle of the app at `app`, its executable.
pub fn program(app: &Path) -> Option<PathBuf> {
    Some(app.parent()?.parent()?.join(PROGRAM))
}

fn domain() -> String {
    format!("gui/{}", rustix::process::getuid().as_raw())
}

// The rule is about Windows, which has no launchd.
#[allow(clippy::disallowed_methods)]
fn launchctl(args: &[&str]) -> Result<Output> {
    let program = "/bin/launchctl";
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| Error::Io {
            path: program.into(),
            source,
        })
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests;
