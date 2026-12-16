//! Plug-in `PtyLauncher` abstraction and `holder_protocol` client managing
//! detached `sheprd-acp pty-holder` processes.

use std::{
    io::{self, BufReader, BufWriter},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Sender, bounded};
use sheprd_client::private_endpoint::{Closer, Connection, Writer};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, MAX_FRAME_SIZE, TerminalMetaUpdate,
        read_from_holder, read_hello, write_to_holder,
    },
    protocol::TerminalId,
};

use super::{Error, Result};

const HOLDER_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HOLDER_HELLO_TIMEOUT: Duration = Duration::from_secs(3);
const HOLDER_SCROLLBACK_TIMEOUT: Duration = Duration::from_secs(5);

static NEXT_HOLDER_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Specification for launching one detached `pty-holder` process.
#[derive(Clone, Debug)]
pub(crate) struct SpawnPtySpec {
    pub terminal_id: TerminalId,
    pub socket_path: PathBuf,
    pub scrollback_dir: PathBuf,
    pub boot_id: BootId,
    pub cwd: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    pub restore_banner: Option<String>,
}

/// Live connection to a detached `pty-holder` after receiving its [`HolderHello`].
pub(crate) struct AttachedHolder {
    pub hello: HolderHello,
    reader: BufReader<sheprd_client::private_endpoint::Reader>,
    writer: BufWriter<Writer>,
    closer: Closer,
}

impl AttachedHolder {
    /// Splits `connection` and reads the initial [`HolderHello`].
    pub(crate) fn from_connection(connection: Connection) -> Result<Self> {
        let (mut reader, writer, closer) = connection.split()?;
        set_read_timeout(&mut reader, Some(HOLDER_HELLO_TIMEOUT))?;
        let mut reader = BufReader::new(reader);
        let hello = read_hello(&mut reader)
            .map_err(Error::Core)?
            .ok_or_else(|| Error::HolderProtocol("holder closed before HolderHello".to_owned()))?;
        set_read_timeout(reader.get_mut(), None)?;
        Ok(Self {
            hello,
            reader,
            writer: BufWriter::new(writer),
            closer,
        })
    }

    /// Sends a non-preserving shutdown command to a probed live holder and
    /// closes the socket without spawning a supervision reader thread.
    pub(crate) fn shutdown_and_close(mut self) {
        let _ = write_to_holder(
            &mut self.writer,
            &DaemonToHolder::Shutdown {
                preserve_shell: false,
            },
        );
        self.closer.close();
    }
}

/// Applies or clears a read timeout on a private-endpoint reader.
///
/// On macOS/BSD, `setsockopt(SO_RCVTIMEO)` returns `EINVAL` (`InvalidInput`)
/// once the peer has already closed a Unix domain socket — even when buffered
/// frames (such as `HolderHello` + `Exited` from a short-lived command) are
/// still waiting to be read. Because reads on a peer-closed socket cannot block
/// indefinitely, `InvalidInput` is treated as a no-op so trailing frames are
/// never lost.
pub(crate) fn set_read_timeout(
    reader: &mut sheprd_client::private_endpoint::Reader,
    timeout: Option<Duration>,
) -> io::Result<()> {
    match reader.set_timeout(timeout) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        Err(error) => Err(error),
    }
}

/// Asynchronous updates pushed from a [`HolderHandle`] reader thread back to the daemon.
#[derive(Clone, Debug)]
pub(crate) enum HolderEvent {
    Meta {
        id: TerminalId,
        connection_id: u64,
        meta: Box<TerminalMetaUpdate>,
    },
    Exited {
        id: TerminalId,
        connection_id: u64,
        code: Option<i32>,
        signal: Option<i32>,
    },
    Disconnected {
        id: TerminalId,
        connection_id: u64,
        clean_detach: bool,
    },
}

/// Abstraction for launching or reattaching to detached PTY holders.
///
/// Production uses [`ProcessPtyLauncher`] (`current_exe() pty-holder ...`);
/// tests inject an in-process fake holder speaking `holder_protocol`.
pub(crate) trait PtyLauncher: Send + Sync {
    fn spawn(&self, spec: &SpawnPtySpec) -> Result<AttachedHolder>;
    fn probe_and_attach(&self, socket_path: &Path) -> Result<Option<AttachedHolder>>;
}

/// Production launcher that spawns detached `sheprd-acp pty-holder` processes.
#[derive(Debug, Default)]
pub(crate) struct ProcessPtyLauncher;

impl PtyLauncher for ProcessPtyLauncher {
    fn spawn(&self, spec: &SpawnPtySpec) -> Result<AttachedHolder> {
        let exe = std::env::current_exe().map_err(|source| Error::PtyLaunch { source })?;
        let mut command = sheprd_client::new_command(exe);
        command
            .arg("pty-holder")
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
            .arg(spec.rows.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(banner) = &spec.restore_banner {
            command.arg("--restore-banner").arg(banner);
        }
        // Pass session environment through the child's private process
        // environment rather than argv (`--env`), so secrets never appear in
        // world-readable process listings (`/proc/<pid>/cmdline`).
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        if !spec.argv.is_empty() {
            command.arg("--").args(&spec.argv);
        }
        // On Unix, `pty-holder` itself calls `setsid()` to create a detached
        // session; calling `process_group(0)` here would prevent `setsid()`.
        // On Windows, spawn with Job-Object breakaway + fallback flags.
        #[cfg(windows)]
        let _child = spawn_detached(&mut command).map_err(|source| Error::PtyLaunch { source })?;
        #[cfg(not(windows))]
        let _child = command
            .spawn()
            .map_err(|source| Error::PtyLaunch { source })?;
        wait_and_connect_holder(&spec.socket_path, HOLDER_CONNECT_TIMEOUT)
    }

    fn probe_and_attach(&self, socket_path: &Path) -> Result<Option<AttachedHolder>> {
        probe_holder_socket(socket_path)
    }
}

/// Connects to an already-running `pty-holder` socket if reachable, returning
/// `Ok(None)` when no holder is listening.
pub(crate) fn probe_holder_socket(socket_path: &Path) -> Result<Option<AttachedHolder>> {
    let connection = match Connection::connect(socket_path, Duration::from_millis(300)) {
        Ok(connection) => connection,
        Err(error) if is_endpoint_unavailable(&error) => return Ok(None),
        Err(error) => return Err(Error::Io(error)),
    };
    AttachedHolder::from_connection(connection).map(Some)
}

/// Polls until `socket_path` accepts a connection and greets with [`HolderHello`].
pub(crate) fn wait_and_connect_holder(
    socket_path: &Path,
    timeout: Duration,
) -> Result<AttachedHolder> {
    let deadline = Instant::now() + timeout;
    loop {
        match probe_holder_socket(socket_path) {
            Ok(Some(attached)) => return Ok(attached),
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(15));
            }
            Ok(None) => {
                return Err(Error::HolderProtocol(format!(
                    "timed out waiting for holder socket {}",
                    socket_path.display()
                )));
            }
            Err(Error::Io(ref err)) if is_pipe_busy(err) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Returns `true` when `error` indicates a local socket or Windows named pipe
/// has no live listener accepting connections.
pub(crate) fn is_endpoint_unavailable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused | io::ErrorKind::BrokenPipe
    )
}

/// Returns `true` when `error` is Windows `ERROR_PIPE_BUSY` (`231`), indicating
/// all named-pipe instances are momentarily occupied during a reconnect race.
pub(crate) fn is_pipe_busy(error: &io::Error) -> bool {
    const WINDOWS_ERROR_PIPE_BUSY: i32 = 231;
    error.raw_os_error() == Some(WINDOWS_ERROR_PIPE_BUSY)
}

type ScrollbackWaiter = Arc<Mutex<Option<Sender<Result<Vec<u8>>>>>>;

/// Live client handle to one detached `pty-holder`.
pub(crate) struct HolderHandle {
    pub connection_id: u64,
    writer: Mutex<BufWriter<Writer>>,
    closer: Closer,
    detached_cleanly: Arc<AtomicBool>,
    pending_scrollback: ScrollbackWaiter,
}

/// Staged reader returned by [`HolderHandle::prepare`].
///
/// The background reader thread is NOT spawned until [`HolderObserver::start`]
/// is called, guaranteeing the daemon persists the terminal record and inserts
/// the [`HolderHandle`] BEFORE any `Meta`, `Exited`, or `Disconnected` events
/// can reach the supervisor loop.
pub(crate) struct HolderObserver {
    connection_id: u64,
    terminal_id: TerminalId,
    reader: BufReader<sheprd_client::private_endpoint::Reader>,
    detached_cleanly: Arc<AtomicBool>,
    pending_scrollback: ScrollbackWaiter,
}

impl HolderObserver {
    /// Spawns the background reader thread forwarding metadata and exit events
    /// to `events`.
    pub(crate) fn start(mut self, events: Sender<HolderEvent>) -> Result<()> {
        let connection_id = self.connection_id;
        let terminal_id = self.terminal_id;
        let detached_cleanly = self.detached_cleanly;
        let pending_scrollback = self.pending_scrollback;
        thread::Builder::new()
            .name(format!("daemon-pty-{}", terminal_id.as_str()))
            .spawn(move || {
                let mut scrollback_buf: Vec<u8> = Vec::new();
                while let Ok(Some(message)) = read_from_holder(&mut self.reader) {
                    match message {
                        HolderToDaemon::Output { .. } => {}
                        HolderToDaemon::Meta(meta) => {
                            let _ = events.send(HolderEvent::Meta {
                                id: terminal_id.clone(),
                                connection_id,
                                meta,
                            });
                        }
                        HolderToDaemon::Exited { code, signal } => {
                            let _ = events.send(HolderEvent::Exited {
                                id: terminal_id.clone(),
                                connection_id,
                                code,
                                signal,
                            });
                        }
                        HolderToDaemon::ScrollbackChunk { bytes, eof, .. } => {
                            let room = MAX_FRAME_SIZE.saturating_sub(scrollback_buf.len());
                            if room > 0 {
                                let take = room.min(bytes.len());
                                scrollback_buf.extend_from_slice(&bytes[..take]);
                            }
                            if eof {
                                let data = std::mem::take(&mut scrollback_buf);
                                let waiter = pending_scrollback
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                                    .take();
                                if let Some(tx) = waiter {
                                    let _ = tx.send(Ok(data));
                                }
                            }
                        }
                    }
                }
                if let Some(tx) = pending_scrollback
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take()
                {
                    let _ = tx.send(Err(Error::HolderProtocol(
                        "holder disconnected before scrollback finished".to_owned(),
                    )));
                }
                let _ = events.send(HolderEvent::Disconnected {
                    id: terminal_id,
                    connection_id,
                    clean_detach: detached_cleanly.load(Ordering::Acquire),
                });
            })?;
        Ok(())
    }
}

impl HolderHandle {
    /// Prepares a [`HolderHandle`] and staged [`HolderObserver`] for `attached`
    /// without starting the reader thread yet. Callers must register the
    /// terminal record and handle first, then call [`HolderObserver::start`].
    pub(crate) fn prepare(attached: AttachedHolder) -> Result<(Arc<Self>, HolderObserver)> {
        let AttachedHolder {
            hello,
            reader,
            writer,
            closer,
        } = attached;
        let connection_id = NEXT_HOLDER_CONNECTION_ID.fetch_add(1, Ordering::Relaxed);
        let detached_cleanly = Arc::new(AtomicBool::new(false));
        let pending_scrollback: ScrollbackWaiter = Arc::new(Mutex::new(None));
        let handle = Arc::new(Self {
            connection_id,
            writer: Mutex::new(writer),
            closer: closer.try_clone()?,
            detached_cleanly: Arc::clone(&detached_cleanly),
            pending_scrollback: Arc::clone(&pending_scrollback),
        });
        let observer = HolderObserver {
            connection_id,
            terminal_id: hello.terminal_id,
            reader,
            detached_cleanly,
            pending_scrollback,
        };
        Ok((handle, observer))
    }

    pub(crate) fn send(&self, message: &DaemonToHolder) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_to_holder(&mut *writer, message).map_err(Error::Core)
    }

    pub(crate) fn send_input(&self, bytes: Vec<u8>) -> Result<()> {
        self.send(&DaemonToHolder::Input { bytes })
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.send(&DaemonToHolder::Resize {
            cols,
            rows,
            pixel_w: 0,
            pixel_h: 0,
        })
    }

    pub(crate) fn read_scrollback(&self, max_bytes: usize) -> Result<Vec<u8>> {
        let (tx, rx) = bounded(1);
        {
            let mut slot = self
                .pending_scrollback
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if slot.is_some() {
                return Err(Error::HolderProtocol(
                    "another scrollback read is already in flight".to_owned(),
                ));
            }
            *slot = Some(tx);
        }
        if let Err(error) = self.send(&DaemonToHolder::ReadScrollback { max_bytes }) {
            let _ = self
                .pending_scrollback
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            return Err(error);
        }
        match rx.recv_timeout(HOLDER_SCROLLBACK_TIMEOUT) {
            Ok(result) => result,
            Err(_) => {
                let _ = self
                    .pending_scrollback
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take();
                Err(Error::HolderProtocol(
                    "timed out waiting for holder scrollback".to_owned(),
                ))
            }
        }
    }

    /// Terminates the holder and its shell (used by `Op::KillTerminal`).
    pub(crate) fn kill(&self) {
        self.detached_cleanly.store(true, Ordering::Release);
        let _ = self.send(&DaemonToHolder::Shutdown {
            preserve_shell: false,
        });
        self.closer.close();
    }

    /// Disconnects the daemon without stopping the detached `pty-holder` or its shell.
    pub(crate) fn detach_preserving_shell(&self) {
        self.detached_cleanly.store(true, Ordering::Release);
        self.closer.close();
    }
}

/// Windows `CreateProcessW` creation flags for fully detached background
/// holders and workers: new process group, no inherited console, breakaway from
/// the parent's Job Object (so stopping/upgrading the daemon or Task Scheduler
/// job never kills live shells or chats), and no console window.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WINDOWS_DETACHED_FLAGS: u32 =
    0x0000_0200 | 0x0000_0008 | 0x0100_0000 | 0x0800_0000;

/// Fallback Windows creation flags used when the parent's Job Object disallows
/// `CREATE_BREAKAWAY_FROM_JOB` (`ERROR_ACCESS_DENIED`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) const WINDOWS_DETACHED_FALLBACK_FLAGS: u32 = 0x0000_0200 | 0x0000_0008 | 0x0800_0000;

/// Puts `command` in its own detached process group/session so killing or
/// upgrading `sheprd-acp daemon` never terminates the child.
pub(crate) fn detach_process_group(command: &mut std::process::Command) {
    #[cfg(unix)]
    {
        std::os::unix::process::CommandExt::process_group(command, 0);
    }
    #[cfg(windows)]
    {
        std::os::windows::process::CommandExt::creation_flags(command, WINDOWS_DETACHED_FLAGS);
    }
}

/// Spawns `command` detached from the parent process group / Windows Job Object.
///
/// On Windows, first spawns with [`WINDOWS_DETACHED_FLAGS`] (including
/// `CREATE_BREAKAWAY_FROM_JOB`). If the parent runs inside a restricted Job
/// Object that denies breakaway (`ERROR_ACCESS_DENIED`), retries once with
/// [`WINDOWS_DETACHED_FALLBACK_FLAGS`].
pub(crate) fn spawn_detached(
    command: &mut std::process::Command,
) -> io::Result<std::process::Child> {
    detach_process_group(command);
    #[cfg(windows)]
    {
        match command.spawn() {
            Ok(child) => Ok(child),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                std::os::windows::process::CommandExt::creation_flags(
                    command,
                    WINDOWS_DETACHED_FALLBACK_FLAGS,
                );
                command.spawn()
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        command.spawn()
    }
}
