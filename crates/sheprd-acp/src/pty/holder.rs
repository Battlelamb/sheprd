//! Detached `sheprd-acp pty-holder` process owning one live PTY, its rotating
//! disk scrollback `RingLog`, streaming OSC metadata extraction, and
//! multi-client `private_endpoint` server.
//!
//! Because `pty-holder` detaches into its own session (`setsid` on Unix),
//! killing, crashing, or upgrading the parent `sheprd-acp daemon` never
//! interrupts the running shell. The new daemon simply reconnects to
//! `ptys/<terminal_id>.sock` and continues streaming + reading scrollback.

use std::{
    collections::{BTreeMap, VecDeque},
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded, select};
use sheprd_client::private_endpoint::{Closer, Connection, Listener, release};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, Process, ProgramStatusUpdate, PromptMark,
        ResumeReport, TerminalId, TerminalMetaUpdate, read_from_daemon, write_hello,
        write_to_daemon_unflushed,
    },
    scrollback::{DEFAULT_SEGMENT_BYTES, MAX_SEGMENTS, REPLAY_RESET_SUFFIX, RingLog},
};

use super::{
    Error, Result,
    host::{PtyExitStatus, PtyHost, PtySpawnConfig, generate_osc7577_token, normalize_dimensions},
    input_queue::{InputQueueError, PtyInputQueue},
    osc::{OscEvent, OscScanner},
};

/// Main coordinator tick for coalesced ring-log flushes and metadata polling.
const LOOP_TICK: Duration = Duration::from_millis(50);
/// Coalesce interval for syncing `RingLog` writes to disk.
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);
/// Interval for polling OS foreground `cwd` and process identity.
const META_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Maximum time to wait for a child exit code after PTY EOF.
const EXIT_REAP_GRACE: Duration = Duration::from_secs(2);
/// Maximum time to wait for trailing PTY output / EOF after child exit is detected.
const EXIT_DRAIN_GRACE: Duration = Duration::from_millis(500);
/// Maximum time to wait for client writer threads to flush `Exited`.
const CLIENT_DRAIN_GRACE: Duration = Duration::from_millis(500);
/// Raw PTY read chunk size (32 KiB).
const PTY_READ_BUF: usize = 32 * 1024;
/// Maximum scrollback bytes carried in one `ScrollbackChunk` frame (256 KiB).
const SCROLLBACK_CHUNK_BYTES: usize = 256 * 1024;
/// Upper bound on a single `ReadScrollback` request (8 MiB = 2 × 4 MiB segments).
const MAX_SCROLLBACK_READ: usize = (DEFAULT_SEGMENT_BYTES as usize) * MAX_SEGMENTS;
/// Bounded coordinator event queue capacity.
const EVENT_QUEUE: usize = 256;
/// Maximum queued OSC 7501 capability replies awaiting PTY writer space.
const MAX_PENDING_REPLIES: usize = 32;
/// Readiness line prefix printed to stdout when `--announce-ready` is set.
pub(crate) const READY_PREFIX: &str = "READY ";
/// Bounded per-client outbound frame queue capacity.
const CLIENT_QUEUE: usize = 512;
/// Maximum consecutive frames batched before flushing a client writer.
const WRITE_BATCH: usize = 32;

static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

/// Runtime configuration for a `pty-holder` server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HolderConfig {
    /// Emit `READY <pty_pid>\n` on stdout once scrollback, PTY, and listener are ready.
    pub announce_ready: bool,
    pub argv: Vec<String>,
    pub boot_id: BootId,
    pub cols: u16,
    pub cwd: PathBuf,
    /// Detach into a fresh OS session on startup (true for normal `pty-holder` runs).
    pub detach: bool,
    pub env: Vec<(String, String)>,
    /// Optional post-reboot restore banner to append after sanitizing existing scrollback.
    pub restore_banner: Option<String>,
    pub rows: u16,
    pub scrollback_dir: PathBuf,
    pub session_helper: Option<PathBuf>,
    pub socket_path: PathBuf,
    pub terminal_id: TerminalId,
}

enum OutboundFrame {
    Hello(HolderHello),
    Message(HolderToDaemon),
}

enum HolderEvent {
    ClientCommand {
        ack: Option<Sender<()>>,
        client_id: u64,
        command: DaemonToHolder,
    },
    ClientConnected {
        closer: Closer,
        done: Receiver<()>,
        id: u64,
        tx: Sender<OutboundFrame>,
    },
    ClientDisconnected(u64),
    PtyEof,
    PtyOutput(Vec<u8>),
    #[cfg(unix)]
    Terminate,
}

struct ClientSlot {
    closer: Closer,
    done: Receiver<()>,
    tx: Sender<OutboundFrame>,
}

/// Ensures the Unix socket path is removed when the holder exits.
struct SocketGuard(PathBuf);

impl Drop for SocketGuard {
    fn drop(&mut self) {
        release(&self.0);
    }
}

/// Runs a `pty-holder` process until the PTY child exits, a client requests
/// `Shutdown { preserve_shell: false }`, or `SIGTERM` arrives.
pub(crate) fn run(config: HolderConfig) -> Result<()> {
    #[cfg(unix)]
    if config.detach {
        super::unix::detach_current_process();
    }

    let (cols, rows) = normalize_dimensions(config.cols, config.rows);
    prepare_socket_path(&config.socket_path)?;

    // Claim the endpoint BEFORE modifying scrollback or spawning the child
    // command so a bind race or invalid socket path never runs the command.
    // The accept loop starts only after scrollback and PTY startup succeed, so
    // no client receives HolderHello from a failed launch.
    let listener = Listener::bind(&config.socket_path).map_err(|source| {
        if source.kind() == std::io::ErrorKind::AddrInUse {
            Error::AlreadyListening {
                path: config.socket_path.clone(),
            }
        } else {
            Error::Bind {
                path: config.socket_path.clone(),
                source,
            }
        }
    })?;
    let _socket_guard = SocketGuard(config.socket_path.clone());

    if let Some(banner) = &config.restore_banner {
        super::revive::prepare_revived_scrollback_with_banner(&config.scrollback_dir, banner)?;
    }

    let mut ring_log = RingLog::open(&config.scrollback_dir)?;
    if config.restore_banner.is_none() && !ring_log.is_empty() {
        // Banner-less revival over pre-existing scrollback (e.g. AutoRestart):
        // clear stale modes left by the dead process before fresh shell output.
        let tail = ring_log
            .read_tail(REPLAY_RESET_SUFFIX.len())
            .unwrap_or_default();
        if tail.as_slice() != REPLAY_RESET_SUFFIX {
            let _ = ring_log.append(REPLAY_RESET_SUFFIX);
            let _ = ring_log.flush();
        }
    }
    let osc_token = generate_osc7577_token();

    // Spawn the PTY child BEFORE blocking SIGTERM/SIGHUP so the child shell
    // inherits the standard unblocked signal mask.
    let host = super::host::spawn(PtySpawnConfig {
        argv: config.argv,
        cols,
        cwd: config.cwd.clone(),
        env: config.env,
        osc7577_token: Some(osc_token.clone()),
        pixel_h: 0,
        pixel_w: 0,
        rows,
        session_helper: config.session_helper,
    })?;

    let (events_tx, events_rx) = bounded::<HolderEvent>(EVENT_QUEUE);
    let pty_input = PtyInputQueue::default();
    let (shutdown_tx, shutdown_rx) = bounded::<()>(0);

    #[cfg(unix)]
    install_signal_watcher(events_tx.clone());

    let pty_reader = host.try_clone_reader()?;
    let pty_writer = host.try_clone_writer()?;
    let pty_pid = host.pid();
    spawn_pty_reader(pty_reader, events_tx.clone())?;
    spawn_pty_writer(pty_writer, pty_input.clone())?;
    spawn_accept_loop(listener, events_tx, pty_input.clone(), shutdown_rx)?;

    if config.announce_ready {
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{READY_PREFIX}{pty_pid}");
        let _ = stdout.flush();
    }

    let initial_cwd = config.cwd.to_string_lossy().into_owned();
    let initial_os_cwd = host
        .foreground_cwd()
        .map(|path| path.to_string_lossy().into_owned());
    let initial_fg = host.foreground_process();

    let mut state = HolderState {
        boot_id: config.boot_id,
        clients: BTreeMap::new(),
        cols,
        current_cwd: initial_cwd,
        host,
        last_fg_process: initial_fg,
        last_flush: Instant::now(),
        last_meta_poll: Instant::now(),
        last_os_cwd: initial_os_cwd,
        latest_osc7577: None,
        latest_program_status: None,
        latest_title: None,
        osc: OscScanner::new(Some(osc_token)),
        pending_replies: VecDeque::new(),
        pty_input,
        ring_dirty: false,
        ring_log,
        rows,
        shutdown_tx: Some(shutdown_tx),
        terminal_id: config.terminal_id,
    };

    state.event_loop(&events_rx);
    Ok(())
}

struct HolderState {
    boot_id: BootId,
    clients: BTreeMap<u64, ClientSlot>,
    cols: u16,
    current_cwd: String,
    host: Box<dyn PtyHost>,
    last_fg_process: Option<Process>,
    last_flush: Instant,
    last_meta_poll: Instant,
    last_os_cwd: Option<String>,
    latest_osc7577: Option<ResumeReport>,
    latest_program_status: Option<ProgramStatusUpdate>,
    latest_title: Option<String>,
    osc: OscScanner,
    pending_replies: VecDeque<Vec<u8>>,
    pty_input: PtyInputQueue,
    ring_dirty: bool,
    ring_log: RingLog,
    rows: u16,
    /// Dropped on exit to unblock any client reader threads waiting on PTY input backpressure.
    shutdown_tx: Option<Sender<()>>,
    terminal_id: TerminalId,
}

impl HolderState {
    fn hello(&self) -> HolderHello {
        HolderHello {
            boot_id: self.boot_id.clone(),
            cols: self.cols,
            cwd: self.current_cwd.clone(),
            pid: self.host.pid(),
            ring_seq: self.ring_log.ring_seq(),
            rows: self.rows,
            terminal_id: self.terminal_id.clone(),
        }
    }

    fn event_loop(&mut self, events: &Receiver<HolderEvent>) {
        loop {
            match events.recv_timeout(LOOP_TICK) {
                Ok(event) => {
                    if !self.handle_event(event, events) {
                        break;
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
            }

            if !self.pending_replies.is_empty() {
                self.flush_pending_replies();
            }

            if self.ring_dirty && self.last_flush.elapsed() >= FLUSH_INTERVAL {
                self.flush_ring_log();
            }

            if self.last_meta_poll.elapsed() >= META_POLL_INTERVAL {
                self.poll_os_metadata();
            }

            if let Ok(Some(exit)) = self.host.try_wait_exit() {
                self.drain_until_eof_bounded(events);
                self.finish_with_exit(exit);
                break;
            }
        }
    }

    fn handle_event(&mut self, event: HolderEvent, events: &Receiver<HolderEvent>) -> bool {
        match event {
            HolderEvent::PtyOutput(bytes) => {
                self.handle_pty_output(bytes);
                true
            }
            HolderEvent::PtyEof => {
                self.drain_pending_output(events);
                let exit = self.reap_exit_bounded();
                self.finish_with_exit(exit);
                false
            }
            HolderEvent::ClientConnected {
                id,
                tx,
                closer,
                done,
            } => {
                let hello = self.hello();
                if tx.try_send(OutboundFrame::Hello(hello)).is_ok() {
                    if let Some(meta) = self.retained_meta_snapshot() {
                        let _ = tx
                            .try_send(OutboundFrame::Message(HolderToDaemon::Meta(Box::new(meta))));
                    }
                    self.clients.insert(id, ClientSlot { closer, done, tx });
                } else {
                    closer.close();
                }
                true
            }
            HolderEvent::ClientDisconnected(id) => {
                if let Some(slot) = self.clients.remove(&id) {
                    slot.closer.close();
                }
                true
            }
            HolderEvent::ClientCommand {
                ack,
                client_id,
                command,
            } => {
                let keep_running = self.handle_command(client_id, command);
                if let Some(ack) = ack {
                    let _ = ack.try_send(());
                }
                keep_running
            }
            #[cfg(unix)]
            HolderEvent::Terminate => {
                self.flush_ring_log();
                self.pty_input.close();
                let _ = self.shutdown_tx.take();
                self.disconnect_all_clients();
                false
            }
        }
    }

    fn handle_pty_output(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let seq = match self.ring_log.append(&bytes) {
            Ok(seq) => {
                self.ring_dirty = true;
                seq
            }
            Err(_) => self.ring_log.ring_seq(),
        };

        let scanned = self.osc.feed(&bytes);
        for reply in &scanned.replies {
            if self.pending_replies.len() < MAX_PENDING_REPLIES {
                self.pending_replies.push_back(reply.clone());
            }
        }
        self.flush_pending_replies();

        let mut should_poll_os = false;
        for event in &scanned.events {
            match event {
                OscEvent::Cwd(path) => {
                    self.current_cwd = path.to_string_lossy().into_owned();
                    self.last_os_cwd = self
                        .host
                        .foreground_cwd()
                        .map(|p| p.to_string_lossy().into_owned());
                }
                OscEvent::Title(title) => {
                    self.latest_title = Some(title.clone());
                }
                OscEvent::Resume(report) => {
                    self.latest_osc7577 = Some(report.clone());
                }
                OscEvent::Prompt(mark) => {
                    if matches!(mark, PromptMark::PromptStart) {
                        self.latest_program_status = None;
                    }
                    should_poll_os = true;
                }
                OscEvent::ProgramStatus(status) => {
                    let state = status.state.to_agent_status();
                    if state == sheprd_client::protocol::AgentStatus::Unknown {
                        self.latest_program_status = None;
                    } else {
                        let reporter = status.app.clone().or_else(|| {
                            self.latest_program_status
                                .as_ref()
                                .and_then(|prev| prev.reporter.clone())
                        });
                        self.latest_program_status = Some(ProgramStatusUpdate { state, reporter });
                    }
                }
            }
        }

        self.broadcast(HolderToDaemon::Output { seq, bytes });
        for meta in scanned.meta_updates() {
            self.broadcast(HolderToDaemon::Meta(Box::new(meta)));
        }
        if should_poll_os {
            self.poll_os_metadata();
        }
    }

    fn handle_command(&mut self, client_id: u64, command: DaemonToHolder) -> bool {
        match command {
            // `DaemonToHolder::Input` is delivered directly by each client reader
            // thread with lossless backpressure; this arm only handles direct
            // internal invocations if any.
            DaemonToHolder::Input { bytes } => {
                if !bytes.is_empty() && self.pending_replies.len() < MAX_PENDING_REPLIES {
                    self.pending_replies.push_back(bytes);
                    self.flush_pending_replies();
                }
                true
            }
            DaemonToHolder::Resize {
                cols,
                rows,
                pixel_w,
                pixel_h,
            } => {
                let (cols, rows) = normalize_dimensions(cols, rows);
                self.cols = cols;
                self.rows = rows;
                let _ = self.host.resize(cols, rows, pixel_w, pixel_h);
                true
            }
            DaemonToHolder::ReadScrollback { max_bytes } => {
                self.send_scrollback(client_id, max_bytes);
                true
            }
            DaemonToHolder::Signal { sig } => {
                let _ = self.host.signal(sig);
                true
            }
            DaemonToHolder::Shutdown { preserve_shell } => {
                self.flush_ring_log();
                if preserve_shell {
                    // Detach this client cleanly while keeping the holder and
                    // child shell running for daemon restart/upgrade reattach.
                    if let Some(slot) = self.clients.remove(&client_id) {
                        slot.closer.close();
                    }
                    true
                } else {
                    let _ = self.host.kill();
                    let exit = self.reap_exit_bounded();
                    self.finish_with_exit(exit);
                    false
                }
            }
        }
    }

    fn send_scrollback(&mut self, client_id: u64, max_bytes: usize) {
        if self.ring_dirty {
            self.flush_ring_log();
        }
        let capped = max_bytes.min(MAX_SCROLLBACK_READ);
        // Live attach replay strips device queries and side-effecting OSCs
        // without appending the post-reboot reset suffix so live terminal
        // modes (e.g. bracketed paste `?2004h`) remain intact.
        let data = self.ring_log.read_tail_live(capped).unwrap_or_default();
        let ring_seq = self.ring_log.ring_seq();

        if data.is_empty() {
            self.send_to_client(
                client_id,
                HolderToDaemon::ScrollbackChunk {
                    offset: ring_seq,
                    bytes: Vec::new(),
                    eof: true,
                },
            );
            return;
        }

        let start_offset = ring_seq.saturating_sub(data.len() as u64);
        let chunks: Vec<&[u8]> = data.chunks(SCROLLBACK_CHUNK_BYTES).collect();
        let last_idx = chunks.len().saturating_sub(1);
        let mut cursor = 0u64;
        for (idx, chunk) in chunks.into_iter().enumerate() {
            let offset = start_offset.saturating_add(cursor);
            cursor = cursor.saturating_add(chunk.len() as u64);
            let sent = self.send_to_client(
                client_id,
                HolderToDaemon::ScrollbackChunk {
                    offset,
                    bytes: chunk.to_vec(),
                    eof: idx == last_idx,
                },
            );
            if !sent {
                break;
            }
        }
    }

    fn poll_os_metadata(&mut self) {
        self.last_meta_poll = Instant::now();
        let mut update = TerminalMetaUpdate::default();
        let mut changed = false;

        if let Some(cwd_path) = self.host.foreground_cwd() {
            let os_cwd = cwd_path.to_string_lossy().into_owned();
            if self.last_os_cwd.as_deref() != Some(os_cwd.as_str()) {
                self.last_os_cwd = Some(os_cwd.clone());
                if self.current_cwd != os_cwd {
                    self.current_cwd = os_cwd.clone();
                    update.cwd = Some(os_cwd);
                    changed = true;
                }
            }
        }

        if let Some(fg) = self.host.foreground_process()
            && self.last_fg_process.as_ref() != Some(&fg)
        {
            self.last_fg_process = Some(fg.clone());
            update.fg_process = Some(fg);
            changed = true;
        }

        if changed {
            self.broadcast(HolderToDaemon::Meta(Box::new(update)));
        }
    }

    fn send_to_client(&mut self, client_id: u64, message: HolderToDaemon) -> bool {
        let Some(slot) = self.clients.get(&client_id) else {
            return false;
        };
        match slot.tx.try_send(OutboundFrame::Message(message)) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                if let Some(removed) = self.clients.remove(&client_id) {
                    removed.closer.close();
                }
                false
            }
        }
    }

    fn broadcast(&mut self, message: HolderToDaemon) {
        let mut drop_ids = Vec::new();
        for (&id, slot) in &self.clients {
            if slot
                .tx
                .try_send(OutboundFrame::Message(message.clone()))
                .is_err()
            {
                drop_ids.push(id);
            }
        }
        for id in drop_ids {
            if let Some(slot) = self.clients.remove(&id) {
                slot.closer.close();
            }
        }
    }

    fn retained_meta_snapshot(&self) -> Option<TerminalMetaUpdate> {
        if self.latest_title.is_none()
            && self.latest_osc7577.is_none()
            && self.latest_program_status.is_none()
            && self.last_fg_process.is_none()
        {
            return None;
        }
        Some(TerminalMetaUpdate {
            title: self.latest_title.clone(),
            fg_process: self.last_fg_process.clone(),
            osc7577: self.latest_osc7577.clone(),
            program_status: self.latest_program_status.clone(),
            ..TerminalMetaUpdate::default()
        })
    }

    fn drain_pending_output(&mut self, events: &Receiver<HolderEvent>) {
        while let Ok(event) = events.try_recv() {
            if let HolderEvent::PtyOutput(bytes) = event {
                self.handle_pty_output(bytes);
            }
        }
    }

    fn drain_until_eof_bounded(&mut self, events: &Receiver<HolderEvent>) {
        let deadline = Instant::now() + EXIT_DRAIN_GRACE;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            match events.recv_timeout(remaining) {
                Ok(HolderEvent::PtyOutput(bytes)) => self.handle_pty_output(bytes),
                Ok(HolderEvent::PtyEof) => {
                    self.drain_pending_output(events);
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    fn reap_exit_bounded(&mut self) -> PtyExitStatus {
        let deadline = Instant::now() + EXIT_REAP_GRACE;
        loop {
            if let Ok(Some(status)) = self.host.try_wait_exit() {
                return status;
            }
            if Instant::now() >= deadline {
                return PtyExitStatus::default();
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn finish_with_exit(&mut self, exit: PtyExitStatus) {
        self.flush_ring_log();
        self.pty_input.close();
        let _ = self.shutdown_tx.take();
        self.broadcast(HolderToDaemon::Exited {
            code: exit.code,
            signal: exit.signal,
        });
        self.drain_and_close_clients();
    }

    fn flush_pending_replies(&mut self) {
        while let Some(reply) = self.pending_replies.front() {
            match self.pty_input.push(reply.clone()) {
                Ok(()) => {
                    let _ = self.pending_replies.pop_front();
                }
                Err(InputQueueError::Full) => break,
                Err(InputQueueError::Closed) => {
                    self.pending_replies.clear();
                    break;
                }
            }
        }
    }

    fn flush_ring_log(&mut self) {
        let _ = self.ring_log.flush();
        self.ring_dirty = false;
        self.last_flush = Instant::now();
    }

    fn drain_and_close_clients(&mut self) {
        let slots: Vec<ClientSlot> = std::mem::take(&mut self.clients).into_values().collect();
        let waiters: Vec<(Closer, Receiver<()>)> = slots
            .into_iter()
            .map(|slot| {
                // Dropping `slot.tx` tells the writer thread to drain queued frames
                // (including `Exited`), flush, and exit.
                drop(slot.tx);
                (slot.closer, slot.done)
            })
            .collect();
        let deadline = Instant::now() + CLIENT_DRAIN_GRACE;
        for (closer, done) in waiters {
            if let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                let _ = done.recv_timeout(remaining);
            }
            closer.close();
        }
    }

    #[cfg(unix)]
    fn disconnect_all_clients(&mut self) {
        for slot in std::mem::take(&mut self.clients).into_values() {
            drop(slot.tx);
            slot.closer.close();
        }
    }
}

fn prepare_socket_path(socket_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        if socket_path.exists() {
            match UnixStream::connect(socket_path) {
                Ok(_) => {
                    return Err(Error::AlreadyListening {
                        path: socket_path.to_owned(),
                    });
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                    ) =>
                {
                    let _ = std::fs::remove_file(socket_path);
                }
                Err(_) => {}
            }
        }
    }
    #[cfg(not(unix))]
    let _ = socket_path;
    Ok(())
}

fn spawn_pty_reader(mut reader: Box<dyn Read + Send>, tx: Sender<HolderEvent>) -> Result<()> {
    thread::Builder::new()
        .name("pty-holder-read".to_owned())
        .spawn(move || {
            let mut buf = vec![0u8; PTY_READ_BUF];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(HolderEvent::PtyEof);
                        return;
                    }
                    Ok(n) => {
                        if tx.send(HolderEvent::PtyOutput(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        })?;
    Ok(())
}

fn spawn_pty_writer(mut writer: Box<dyn Write + Send>, queue: PtyInputQueue) -> Result<()> {
    thread::Builder::new()
        .name("pty-holder-pty-in".to_owned())
        .spawn(move || {
            while let Some(bytes) = queue.pop() {
                if writer.write_all(&bytes).is_err() {
                    queue.close();
                    return;
                }
            }
        })?;
    Ok(())
}

fn spawn_accept_loop(
    listener: Listener,
    tx: Sender<HolderEvent>,
    pty_input: PtyInputQueue,
    shutdown_rx: Receiver<()>,
) -> Result<()> {
    thread::Builder::new()
        .name("pty-holder-accept".to_owned())
        .spawn(move || {
            loop {
                match listener.accept() {
                    Ok(connection) => {
                        let _ = spawn_client_io(
                            connection,
                            &tx,
                            pty_input.clone(),
                            shutdown_rx.clone(),
                        );
                    }
                    Err(error) if is_transient_accept_error(&error) => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        })?;
    Ok(())
}

fn is_transient_accept_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::WouldBlock
    )
}

fn spawn_client_io(
    connection: Connection,
    events: &Sender<HolderEvent>,
    pty_input: PtyInputQueue,
    shutdown_rx: Receiver<()>,
) -> Result<()> {
    let (reader, writer, closer) = connection.split()?;
    let client_id = NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed);
    let (out_tx, out_rx) = bounded::<OutboundFrame>(CLIENT_QUEUE);
    let (done_tx, done_rx) = bounded::<()>(1);

    let coord_closer = closer.try_clone()?;
    let writer_closer = closer.try_clone()?;
    if events
        .send(HolderEvent::ClientConnected {
            id: client_id,
            tx: out_tx,
            closer: coord_closer,
            done: done_rx,
        })
        .is_err()
    {
        closer.close();
        return Ok(());
    }

    thread::Builder::new()
        .name("pty-holder-write".to_owned())
        .spawn(move || {
            let mut writer = BufWriter::new(writer);
            'write: while let Ok(first) = out_rx.recv() {
                let mut current = Some(first);
                let mut batched = 0;
                while let Some(frame) = current.take() {
                    let result = match frame {
                        OutboundFrame::Hello(hello) => write_hello(&mut writer, &hello),
                        OutboundFrame::Message(message) => {
                            write_to_daemon_unflushed(&mut writer, &message)
                        }
                    };
                    if result.is_err() {
                        break 'write;
                    }
                    batched += 1;
                    if batched < WRITE_BATCH {
                        current = out_rx.try_recv().ok();
                    }
                }
                if writer.flush().is_err() {
                    break;
                }
            }
            let _ = done_tx.try_send(());
            writer_closer.close();
        })?;

    let events_for_reader = events.clone();
    thread::Builder::new()
        .name("pty-holder-client".to_owned())
        .spawn(move || {
            let mut reader = BufReader::new(reader);
            while let Ok(Some(command)) = read_from_daemon(&mut reader) {
                match command {
                    DaemonToHolder::Input { bytes } => {
                        if bytes.is_empty() {
                            continue;
                        }
                        // Enqueue into the bounded non-blocking PTY writer queue so
                        // subsequent `Signal` / `Shutdown` control frames on this
                        // connection remain responsive during large pastes. If the
                        // sender overflows the 16 MiB / 1024-chunk safety cap,
                        // disconnect cleanly rather than silently dropping bytes.
                        if pty_input.push(bytes).is_err() {
                            break;
                        }
                    }
                    command @ DaemonToHolder::Resize { .. } => {
                        // Synchronize resize with the coordinator before reading
                        // any subsequent `Input` so geometry updates stay FIFO.
                        let (ack_tx, ack_rx) = bounded::<()>(1);
                        let queued = select! {
                            send(events_for_reader, HolderEvent::ClientCommand {
                                ack: Some(ack_tx),
                                client_id,
                                command,
                            }) -> res => res.is_ok(),
                            recv(shutdown_rx) -> _ => false,
                        };
                        if !queued {
                            break;
                        }
                        let acked = select! {
                            recv(ack_rx) -> res => res.is_ok(),
                            recv(shutdown_rx) -> _ => false,
                        };
                        if !acked {
                            break;
                        }
                    }
                    command => {
                        let queued = select! {
                            send(events_for_reader, HolderEvent::ClientCommand {
                                ack: None,
                                client_id,
                                command,
                            }) -> res => res.is_ok(),
                            recv(shutdown_rx) -> _ => false,
                        };
                        if !queued {
                            break;
                        }
                    }
                }
            }
            let _ = events_for_reader.send(HolderEvent::ClientDisconnected(client_id));
            closer.close();
        })?;

    Ok(())
}

#[cfg(unix)]
fn install_signal_watcher(events: Sender<HolderEvent>) {
    use nix::sys::signal::{SigSet, Signal};
    let mut signals = SigSet::empty();
    signals.add(Signal::SIGTERM);
    signals.add(Signal::SIGHUP);
    if signals.thread_block().is_err() {
        return;
    }
    let _ = thread::Builder::new()
        .name("pty-holder-signal".to_owned())
        .spawn(move || {
            while let Ok(sig) = signals.wait() {
                if sig == Signal::SIGTERM {
                    let _ = events.send(HolderEvent::Terminate);
                    return;
                }
                // SIGHUP is intentionally ignored so the detached holder survives
                // parent terminal or daemon hangup.
            }
        });
}
