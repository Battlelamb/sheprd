//! Adding a nearby Sheprd that is on another network, Sheprd's side
//! (`docs/relay-plan.md`, Adding a nearby Sheprd from another network).
//! `sheprd-remote-control desktop-pair` runs the code exchange, the claim
//! through the other computer's relays, and saves what `ssh` needs; this
//! starts it and carries its frames over Bluetooth through the [`Station`]
//! (`super::Station`). Tokio stays in that child.
//!
//! [`install`] also points `sheprd-client` at `relay-connect`, so every
//! `ssh` to a machine added this way goes through its relays.

use super::Error;
use sheprd_remote_control::control::desktop::{
    DesktopEnrolled, DesktopKeys, DesktopSaved, MAX_LINE, PairInput, PairOutput,
};
use std::{
    io::{self, BufRead as _, Read as _, Write as _},
    path::PathBuf,
    process::{Child, Stdio},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
    thread,
};

/// Lines waiting in each direction.
const QUEUE: usize = 16;

/// Lets `ssh` reach machines added over Bluetooth, through
/// `sheprd-remote-control relay-connect`, once it is found beside the app, and
/// keeps a warm QUIC relay broker running for the life of the app on Unix
/// when `broker` says this app runs it: a secondary app leaves the broker to
/// the primary (see [`crate::instance`]), and `relay-connect` reaches the
/// relays itself when none answers.
pub(crate) fn install(cx: &mut gpui::App, broker: bool) {
    cx.background_executor()
        .spawn(async move {
            #[cfg(not(unix))]
            let _ = broker;
            let program = crate::bundled::locate(crate::remote::service::PROGRAM);
            let state_dir = crate::remote::state_dir().ok();
            let proxy = program.zip(state_dir).map(|(program, state_dir)| {
                #[cfg(unix)]
                if broker {
                    start_broker(&program, &state_dir);
                }
                sheprd_client::relay_host::RelayProxy { program, state_dir }
            });
            sheprd_client::relay_host::set_relay_proxy(proxy);
        })
        .detach();
}

/// Starts `sheprd-remote-control relay-broker` once per app process, holding
/// its stdin pipe open so it exits cleanly when Sheprd quits.
#[cfg(unix)]
fn start_broker(program: &std::path::Path, state_dir: &std::path::Path) {
    use std::sync::{Mutex, OnceLock};
    static BROKER: OnceLock<Mutex<Option<(Child, std::process::ChildStdin)>>> = OnceLock::new();
    let slot = BROKER.get_or_init(|| Mutex::new(None));
    let mut guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard
        .as_mut()
        .is_some_and(|(child, _)| matches!(child.try_wait(), Ok(None)))
    {
        return;
    }
    let mut command = sheprd_client::new_command(program);
    command
        .arg("relay-broker")
        .arg("--state-dir")
        .arg(state_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            if let Some(stdin) = child.stdin.take() {
                *guard = Some((child, stdin));
            } else {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        Err(error) => {
            tracing::debug!(%error, "Could not start relay broker; relay-connect will dial directly");
        }
    }
}

/// A running `desktop-pair`: its lines arrive on `outputs`. Dropping it
/// closes its input, which cancels, and kills and waits for that exact
/// child on its own thread.
pub(crate) struct Pairing {
    pub(crate) outputs: Receiver<PairOutput>,
    inputs: SyncSender<String>,
    /// Dropped with the pairing, which wakes the reaper.
    _stop: mpsc::Sender<()>,
}

impl Pairing {
    /// Starts `desktop-pair` naming this computer `name`, over Bluetooth,
    /// or from the pairing `link` pasted, which it reads from its input,
    /// never its command line. Blocking: run it off the UI thread.
    pub(crate) fn spawn(name: &str, link: Option<&str>) -> Result<Self, Error> {
        let program = crate::bundled::locate(crate::remote::service::PROGRAM)
            .ok_or(Error::Missing(crate::remote::service::PROGRAM))?;
        let state_dir: PathBuf = crate::remote::state_dir().map_err(|_| Error::NoStateDir)?;
        let mut command = sheprd_client::new_command(program);
        command.arg("desktop-pair").arg("--name").arg(name);
        if link.is_some() {
            command.arg("--link");
        }
        let mut child = command
            .arg("--state-dir")
            .arg(state_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(Error::Spawn)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            reap(child);
            return Err(Error::Pipe("standard"));
        };
        let (outputs_in, outputs) = mpsc::sync_channel(QUEUE);
        thread::spawn(move || {
            let mut reader = io::BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match (&mut reader).take(MAX_LINE as u64 + 1).read_line(&mut line) {
                    Ok(0) | Err(_) => return,
                    Ok(_) if line.len() > MAX_LINE => return,
                    Ok(_) => {}
                }
                let Ok(output) = serde_json::from_str::<PairOutput>(line.trim_end()) else {
                    continue;
                };
                if outputs_in.send(output).is_err() {
                    return;
                }
            }
        });
        let (inputs, lines) = mpsc::sync_channel::<String>(QUEUE);
        if let Some(link) = link {
            let line = serde_json::to_string(&PairInput::Link {
                link: link.to_owned(),
            })
            .map_err(|_| Error::Pipe("standard"))?;
            // The queue is empty: this cannot be full.
            let _ = inputs.try_send(line);
        }
        thread::spawn(move || {
            let mut stdin = stdin;
            for line in lines {
                if stdin
                    .write_all(line.as_bytes())
                    .and_then(|()| stdin.write_all(b"\n"))
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    return;
                }
            }
            // Closing its input cancels the pairing.
        });
        let (stop, stopped) = mpsc::channel::<()>();
        thread::spawn(move || {
            let _ = stopped.recv();
            reap(child);
        });
        Ok(Self {
            outputs,
            inputs,
            _stop: stop,
        })
    }

    /// Hands the child what the other computer answered over Bluetooth.
    pub(crate) fn frame(&self, data: &[u8]) {
        let Ok(line) = serde_json::to_string(&PairInput::frame(data)) else {
            return;
        };
        if let Err(TrySendError::Full(_)) = self.inputs.try_send(line) {
            tracing::warn!("a nearby frame was dropped: the pairing is not reading");
        }
    }
}

impl Pairing {
    /// Hands the child what its claim asks of the fleet; it claims then.
    pub(crate) fn claim(
        &self,
        fleet: Option<sheprd_remote_control::control::fleet::bluetooth::ClaimFleet>,
    ) {
        let Ok(line) = serde_json::to_string(&PairInput::Claim { fleet }) else {
            return;
        };
        if self.inputs.try_send(line).is_err() {
            tracing::warn!("the nearby claim could not be handed to the pairing");
        }
    }
}

/// Kills and waits for `child`, which this thread owns.
fn reap(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs `sheprd-remote-control desktop-keys` to load or create this computer's
/// desktop public keys and read its own relay host id if present. Blocking.
pub(crate) fn keys() -> Result<DesktopKeys, String> {
    use crate::i18n::errors::Localize as _;
    let program = crate::bundled::locate(crate::remote::service::PROGRAM)
        .ok_or_else(|| Error::Missing(crate::remote::service::PROGRAM).localize())?;
    let state_dir: PathBuf =
        crate::remote::state_dir().map_err(|_| Error::NoStateDir.localize())?;
    let output = sheprd_client::new_command(program)
        .arg("desktop-keys")
        .arg("--state-dir")
        .arg(state_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| Error::Spawn(error).localize())?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if message.is_empty() {
            crate::i18n::fl!("devices-nearby-desktop-keys-failed")
        } else {
            message
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|error| Error::Malformed(error).localize())
}

/// Runs `sheprd-remote-control desktop-save` to write a target's relay record
/// and pinned SSH host keys locally. Blocking.
pub(crate) fn save_enrolled(enrolled: &DesktopEnrolled) -> Result<DesktopSaved, String> {
    use crate::i18n::errors::Localize as _;
    let program = crate::bundled::locate(crate::remote::service::PROGRAM)
        .ok_or_else(|| Error::Missing(crate::remote::service::PROGRAM).localize())?;
    let state_dir: PathBuf =
        crate::remote::state_dir().map_err(|_| Error::NoStateDir.localize())?;
    let payload =
        serde_json::to_vec(enrolled).map_err(|error| Error::Malformed(error).localize())?;
    let mut child = sheprd_client::new_command(program)
        .arg("desktop-save")
        .arg("--state-dir")
        .arg(state_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| Error::Spawn(error).localize())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload);
    }
    let output = child
        .wait_with_output()
        .map_err(|error| Error::Spawn(error).localize())?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if message.is_empty() {
            crate::i18n::fl!("devices-nearby-desktop-save-failed")
        } else {
            message
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|error| Error::Malformed(error).localize())
}
