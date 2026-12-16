//! Client and detached process launcher for `sheprd-acp pty-holder`.
//!
//! Consumed by `sheprd-acp daemon` (PR 2) and end-to-end tests.
#![allow(dead_code)]

use std::{
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use sheprd_client::private_endpoint::{Closer, Connection, Reader, Writer};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, TerminalId, read_from_holder, read_hello,
        write_to_holder,
    },
};

use super::{Error, HOLDER_SUBCOMMAND, Result};

/// Default timeout waiting for a freshly spawned `pty-holder` to bind its endpoint.
const DEFAULT_READY_TIMEOUT: Duration = Duration::from_secs(5);
/// Default handshake timeout when reading `HolderHello`.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const READY_POLL: Duration = Duration::from_millis(15);

/// Parameters for launching a detached `sheprd-acp pty-holder` process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DetachedHolderSpec {
    pub argv: Vec<String>,
    /// Optional explicit `sheprd-acp` executable path; defaults to `std::env::current_exe()`.
    pub binary: Option<PathBuf>,
    pub boot_id: BootId,
    pub cols: u16,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub ready_timeout: Duration,
    pub rows: u16,
    pub scrollback_dir: PathBuf,
    pub socket_path: PathBuf,
    pub terminal_id: TerminalId,
}

impl DetachedHolderSpec {
    pub(crate) fn new(
        terminal_id: TerminalId,
        boot_id: BootId,
        socket_path: PathBuf,
        scrollback_dir: PathBuf,
        cwd: PathBuf,
    ) -> Self {
        Self {
            argv: Vec::new(),
            binary: None,
            boot_id,
            cols: super::host::DEFAULT_COLS,
            cwd,
            env: Vec::new(),
            ready_timeout: DEFAULT_READY_TIMEOUT,
            rows: super::host::DEFAULT_ROWS,
            scrollback_dir,
            socket_path,
            terminal_id,
        }
    }
}

/// Handle returned after spawning a detached `pty-holder`.
///
/// Dropping this handle intentionally leaves the detached holder and its shell
/// running so daemon restarts or upgrades never disrupt live shells.
#[derive(Debug)]
pub(crate) struct DetachedHolderHandle {
    child: Option<Child>,
    pid: u32,
    socket_path: PathBuf,
}

impl DetachedHolderHandle {
    #[allow(dead_code)]
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Reaps the holder child if it has already exited (non-blocking).
    #[allow(dead_code)]
    pub(crate) fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        Ok(child.try_wait()?)
    }

    /// Blocks until the holder process exits (useful in tests after sending
    /// `Shutdown { preserve_shell: false }` or exiting the shell).
    #[allow(dead_code)]
    pub(crate) fn wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        let Some(child) = self.child.as_mut() else {
            return Ok(None);
        };
        Ok(Some(child.wait()?))
    }
}

/// Spawns a detached `sheprd-acp pty-holder` process and waits until its
/// `private_endpoint` is accepting connections.
pub(crate) fn spawn_detached_holder(spec: DetachedHolderSpec) -> Result<DetachedHolderHandle> {
    let binary = match spec.binary {
        Some(path) => path,
        None => std::env::current_exe().map_err(Error::NoBinary)?,
    };

    let mut command = sheprd_client::new_command(&binary);
    command
        .arg(HOLDER_SUBCOMMAND)
        .arg("--id")
        .arg(spec.terminal_id.as_str())
        .arg("--socket")
        .arg(&spec.socket_path)
        .arg("--scrollback-dir")
        .arg(&spec.scrollback_dir)
        .arg("--boot-id")
        .arg(spec.boot_id.as_str())
        .arg("--cwd")
        .arg(&spec.cwd)
        .arg("--cols")
        .arg(spec.cols.to_string())
        .arg("--rows")
        .arg(spec.rows.to_string());

    for (key, value) in &spec.env {
        command.arg("--env").arg(format!("{key}={value}"));
    }
    if !spec.argv.is_empty() {
        command.arg("--").args(&spec.argv);
    }

    // On Unix do NOT set `process_group(0)` here: leaving the child out of its
    // own process group guarantees `setsid()` succeeds inside `pty-holder`.
    // On Windows detachment happens via `CreateProcessW` creation flags.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    let spawn_result = crate::daemon::pty::spawn_detached(&mut command);
    #[cfg(not(windows))]
    let spawn_result = command.spawn();

    let mut child = spawn_result.map_err(|source| Error::Spawn {
        program: binary.to_string_lossy().into_owned(),
        source,
    })?;
    let pid = child.id();

    let deadline = Instant::now() + spec.ready_timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(Error::HolderExitedEarly {
                status: status.code(),
            });
        }
        if let Ok(client) = PtyHolderClient::connect(&spec.socket_path, READY_POLL) {
            let matches = client.hello().terminal_id == spec.terminal_id
                && client.hello().boot_id == spec.boot_id;
            client.close();
            if matches && child.try_wait()?.is_none() {
                return Ok(DetachedHolderHandle {
                    child: Some(child),
                    pid,
                    socket_path: spec.socket_path,
                });
            }
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::HolderReadyTimeout {
                path: spec.socket_path,
            });
        }
        thread::sleep(READY_POLL);
    }
}

/// Connected client speaking [`sheprd_daemon::holder_protocol`] to one live
/// `pty-holder`.
pub(crate) struct PtyHolderClient {
    closer: Closer,
    hello: HolderHello,
    reader: BufReader<Reader>,
    writer: BufWriter<Writer>,
}

impl PtyHolderClient {
    /// Connects to a running `pty-holder` at `socket_path` and completes its
    /// [`HolderHello`] handshake.
    pub(crate) fn connect(socket_path: &Path, timeout: Duration) -> Result<Self> {
        let connection =
            Connection::connect(socket_path, timeout).map_err(|source| Error::Connect {
                path: socket_path.to_owned(),
                source,
            })?;
        let (mut reader, writer, closer) = connection.split()?;
        reader.set_timeout(Some(HELLO_TIMEOUT))?;
        let mut reader = BufReader::new(reader);
        let hello = read_hello(&mut reader)?.ok_or(Error::MissingHello)?;
        reader.get_mut().set_timeout(None)?;
        Ok(Self {
            closer,
            hello,
            reader,
            writer: BufWriter::new(writer),
        })
    }

    pub(crate) fn hello(&self) -> &HolderHello {
        &self.hello
    }

    #[allow(dead_code)]
    pub(crate) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<()> {
        self.reader.get_mut().set_timeout(timeout)?;
        Ok(())
    }

    pub(crate) fn send(&mut self, command: &DaemonToHolder) -> Result<()> {
        write_to_holder(&mut self.writer, command)?;
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn send_input(&mut self, bytes: &[u8]) -> Result<()> {
        self.send(&DaemonToHolder::Input {
            bytes: bytes.to_vec(),
        })
    }

    #[allow(dead_code)]
    pub(crate) fn resize(
        &mut self,
        cols: u16,
        rows: u16,
        pixel_w: u16,
        pixel_h: u16,
    ) -> Result<()> {
        self.send(&DaemonToHolder::Resize {
            cols,
            rows,
            pixel_w,
            pixel_h,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn signal(&mut self, sig: i32) -> Result<()> {
        self.send(&DaemonToHolder::Signal { sig })
    }

    #[allow(dead_code)]
    pub(crate) fn request_scrollback(&mut self, max_bytes: usize) -> Result<()> {
        self.send(&DaemonToHolder::ReadScrollback { max_bytes })
    }

    #[allow(dead_code)]
    pub(crate) fn shutdown(&mut self, preserve_shell: bool) -> Result<()> {
        self.send(&DaemonToHolder::Shutdown { preserve_shell })
    }

    /// Reads the next frame from `pty-holder`, or `Ok(None)` on clean EOF.
    #[allow(dead_code)]
    pub(crate) fn read_frame(&mut self) -> Result<Option<HolderToDaemon>> {
        Ok(read_from_holder(&mut self.reader)?)
    }

    /// Closes this client connection without affecting the detached holder or shell.
    #[allow(dead_code)]
    pub(crate) fn close(&self) {
        self.closer.close();
    }
}
