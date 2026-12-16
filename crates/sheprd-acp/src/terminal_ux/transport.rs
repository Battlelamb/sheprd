//! Unified host transport abstracting local `sheprd-acp daemon` sockets and
//! remote `sheprd-acp ssh <host>` (`multiplex` v3) connections.

use std::{
    io::{self, BufReader, BufWriter, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use sheprd_client::private_endpoint::Connection;
use sheprd_daemon::{
    paths::DaemonPaths,
    protocol::{
        ClientFrame, ClientKind, CommandId, EndpointId, Event, Hello, Op,
        REVISION as PROTOCOL_REVISION, Reply, ReplyBody, Request, ServerFrame, StateSnapshot,
        TerminalId, VERSION as PROTOCOL_VERSION, Welcome, read_frame, write_frame,
    },
};

use super::ssh::{SshConnection, SshOptions, backoff_delay};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const EVENT_QUEUE: usize = 1024;
const REPLY_QUEUE: usize = 64;
const MAX_RECONNECT_ATTEMPTS: u32 = 8;

/// RAII guard that closes a local socket or remote `V3Stream` on drop so
/// stream slots are never leaked on early returns or errors.
pub(crate) struct StreamCloseGuard {
    closer: Option<Box<dyn Fn() + Send + Sync>>,
}

impl StreamCloseGuard {
    pub(crate) fn close_now(&mut self) {
        if let Some(closer) = self.closer.take() {
            (closer)();
        }
    }
}

impl Drop for StreamCloseGuard {
    fn drop(&mut self) {
        self.close_now();
    }
}

/// Bidirectional byte stream used for both local `private_endpoint` sockets
/// and remote `multiplex` v3 streams (`OpenTarget::Terminal` / `OpenTarget::Chat`).
pub(crate) struct StreamPair {
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    guard: StreamCloseGuard,
}

impl StreamPair {
    pub(crate) fn from_connection(connection: Connection) -> io::Result<Self> {
        let (reader, writer, closer) = connection.split()?;
        Ok(Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            guard: StreamCloseGuard {
                closer: Some(Box::new(move || closer.close())),
            },
        })
    }

    pub(crate) fn from_v3(stream: crate::multiplex::v3::V3Stream) -> Self {
        let reader = stream.clone();
        let writer = stream.clone();
        Self {
            reader: Box::new(reader),
            writer: Box::new(writer),
            guard: StreamCloseGuard {
                closer: Some(Box::new(move || stream.close())),
            },
        }
    }

    /// Splits into `(reader, writer, guard)`. Dropping `guard` closes the stream.
    pub(crate) fn into_parts(
        self,
    ) -> (
        Box<dyn Read + Send>,
        Box<dyn Write + Send>,
        StreamCloseGuard,
    ) {
        (self.reader, self.writer, self.guard)
    }
}

/// Active Stream 0 control connection with separated reply and event channels.
struct StreamZero {
    writer: Mutex<BufWriter<Box<dyn Write + Send>>>,
    replies: Receiver<Reply>,
    events: Receiver<Event>,
    disconnected: Arc<AtomicBool>,
    events_dropped: Arc<AtomicBool>,
    _guard: StreamCloseGuard,
    welcome: Welcome,
}

enum HandshakeError {
    /// Daemon closed Stream 0 before sending `Welcome` while a non-`None`
    /// `after_seq` cursor was requested (expired or out-of-range cursor).
    ClosedBeforeWelcome(anyhow::Error),
    Other(anyhow::Error),
}

impl HandshakeError {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::ClosedBeforeWelcome(err) | Self::Other(err) => err,
        }
    }
}

impl StreamZero {
    fn handshake(pair: StreamPair, after_seq: Option<u64>) -> Result<Self> {
        Self::handshake_with_kind(pair, after_seq).map_err(HandshakeError::into_anyhow)
    }

    fn handshake_with_kind(
        pair: StreamPair,
        after_seq: Option<u64>,
    ) -> std::result::Result<Self, HandshakeError> {
        let (reader, writer, guard) = pair.into_parts();
        let mut writer = BufWriter::new(writer);
        let hello = ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: PROTOCOL_VERSION,
            revision: PROTOCOL_REVISION,
            after_seq,
        });
        write_frame(&mut writer, &hello)
            .context("failed to send Stream 0 Hello")
            .map_err(HandshakeError::Other)?;

        let mut reader = BufReader::new(reader);
        let welcome = match read_frame::<_, ServerFrame>(&mut reader) {
            Ok(Some(ServerFrame::Welcome(welcome))) => welcome,
            Ok(_) => {
                let err = anyhow!("daemon closed connection before sending Welcome");
                return Err(if after_seq.is_some() {
                    HandshakeError::ClosedBeforeWelcome(err)
                } else {
                    HandshakeError::Other(err)
                });
            }
            Err(err) => {
                let err = anyhow::Error::from(err).context("failed to read Stream 0 Welcome");
                return Err(if after_seq.is_some() {
                    HandshakeError::ClosedBeforeWelcome(err)
                } else {
                    HandshakeError::Other(err)
                });
            }
        };

        let (reply_tx, reply_rx) = bounded::<Reply>(REPLY_QUEUE);
        let (event_tx, event_rx) = bounded::<Event>(EVENT_QUEUE);
        let disconnected = Arc::new(AtomicBool::new(false));
        let events_dropped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&disconnected);
        let dropped_flag = Arc::clone(&events_dropped);

        thread::Builder::new()
            .name("client-stream0-read".to_owned())
            .spawn(move || {
                read_stream_zero_loop(reader, reply_tx, event_tx, dropped_flag);
                flag.store(true, Ordering::Release);
            })
            .context("failed to spawn Stream 0 reader thread")
            .map_err(HandshakeError::Other)?;

        Ok(Self {
            writer: Mutex::new(writer),
            replies: reply_rx,
            events: event_rx,
            disconnected,
            events_dropped,
            _guard: guard,
            welcome,
        })
    }

    fn call_with_id(&self, id: CommandId, op: Op) -> Result<Reply> {
        let frame = ClientFrame::Request(Request { id, op });
        {
            let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            write_frame(&mut *writer, &frame).context("failed to write Stream 0 request")?;
        }
        let deadline = Instant::now() + RPC_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                bail!("timed out waiting for daemon RPC reply");
            }
            match self.replies.recv_timeout(remaining) {
                Ok(reply) if reply.id == id => return Ok(reply),
                Ok(_) => continue,
                Err(RecvTimeoutError::Timeout) => {
                    bail!("timed out waiting for daemon RPC reply")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("daemon Stream 0 disconnected while waiting for reply")
                }
            }
        }
    }

    fn next_event(&self, timeout: Duration) -> Result<Option<Event>> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Ok(Some(event)),
            Err(RecvTimeoutError::Timeout) => {
                if self.disconnected.load(Ordering::Acquire) {
                    bail!("daemon Stream 0 disconnected")
                }
                Ok(None)
            }
            Err(RecvTimeoutError::Disconnected) => bail!("daemon Stream 0 disconnected"),
        }
    }

    fn take_events_dropped(&self) -> bool {
        if self.events_dropped.swap(false, Ordering::AcqRel) {
            // Drain pre-overflow queued events so a caller's fresh ListState
            // snapshot is not followed by stale buffered notifications.
            while self.events.try_recv().is_ok() {}
            true
        } else {
            false
        }
    }

    fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }
}

pub(crate) fn read_stream_zero_loop(
    mut reader: BufReader<Box<dyn Read + Send>>,
    reply_tx: Sender<Reply>,
    event_tx: Sender<Event>,
    events_dropped: Arc<AtomicBool>,
) {
    while let Ok(Some(frame)) = read_frame::<_, ServerFrame>(&mut reader) {
        match frame {
            ServerFrame::Reply(reply) => {
                if reply_tx.send(reply).is_err() {
                    break;
                }
            }
            ServerFrame::Event(event) => {
                // Keep Stream 0 alive when the consumer falls behind, but
                // flag that events were dropped so the next poll forces a
                // full `ListState` resync instead of leaving waits stalled.
                if event_tx.try_send(event).is_err() {
                    events_dropped.store(true, Ordering::Release);
                }
            }
            ServerFrame::Welcome(_) => {}
        }
    }
}

enum TransportBackend {
    Local {
        paths: DaemonPaths,
    },
    Remote {
        options: SshOptions,
        conn: SshConnection,
    },
}

/// Outcome of polling Stream 0 for the next sequenced [`Event`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NextEvent {
    Event(Event),
    Timeout,
    /// Transport dropped and reconnected cleanly; callers should refresh state
    /// to avoid missing transitions that occurred outside retained event history.
    Reconnected,
}

/// High-level client for talking to a local or SSH-tunneled `sheprd-acp daemon`.
pub(crate) struct HostClient {
    backend: TransportBackend,
    stream0: StreamZero,
    last_seq: u64,
    needs_resync: bool,
    host_label: String,
}

impl HostClient {
    /// Connects to the local daemon (auto-starting it if not yet running).
    pub(crate) fn connect_local(state_dir: Option<PathBuf>) -> Result<Self> {
        let paths = crate::daemon::resolve_paths(state_dir)?;
        crate::daemon::ensure_running(&paths)?;
        let socket_path = paths.daemon_socket_path()?;
        let conn = Connection::connect(&socket_path, CONNECT_TIMEOUT).with_context(|| {
            format!(
                "could not connect to local daemon socket {}",
                socket_path.display()
            )
        })?;
        let pair = StreamPair::from_connection(conn)?;
        let stream0 = StreamZero::handshake(pair, None)?;
        let last_seq = stream0.welcome.seq;
        Ok(Self {
            backend: TransportBackend::Local { paths },
            stream0,
            last_seq,
            needs_resync: false,
            host_label: "local".to_owned(),
        })
    }

    /// Connects to a remote host over `ssh <host> ... SHEPRD_CHAT_MUX_VERSION=3 sheprd-acp multiplex`.
    pub(crate) fn connect_ssh(options: SshOptions) -> Result<Self> {
        let host_label = format!("ssh:{}", options.host);
        let conn = SshConnection::spawn(&options)?;
        let pair = StreamPair::from_v3(conn.stream_zero());
        let stream0 = StreamZero::handshake(pair, None)?;
        let last_seq = stream0.welcome.seq;
        Ok(Self {
            backend: TransportBackend::Remote { options, conn },
            stream0,
            last_seq,
            needs_resync: false,
            host_label,
        })
    }

    #[cfg(test)]
    pub(crate) fn connect_local_existing_socket_for_test(paths: DaemonPaths) -> Result<Self> {
        let socket_path = paths.daemon_socket_path()?;
        let conn = Connection::connect(&socket_path, CONNECT_TIMEOUT)?;
        let pair = StreamPair::from_connection(conn)?;
        let stream0 = StreamZero::handshake(pair, None)?;
        let last_seq = stream0.welcome.seq;
        Ok(Self {
            backend: TransportBackend::Local { paths },
            stream0,
            last_seq,
            needs_resync: false,
            host_label: "local".to_owned(),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_last_seq_for_test(&mut self, seq: u64) {
        self.last_seq = seq;
    }

    pub(crate) fn host_label(&self) -> &str {
        &self.host_label
    }

    pub(crate) fn is_remote(&self) -> bool {
        matches!(self.backend, TransportBackend::Remote { .. })
    }

    /// Returns the local scrollback directory for `terminal_id` when connected locally.
    pub(crate) fn local_scrollback_dir(&self, terminal_id: &TerminalId) -> Option<PathBuf> {
        match &self.backend {
            TransportBackend::Local { paths } => paths.scrollback_dir(terminal_id).ok(),
            TransportBackend::Remote { .. } => None,
        }
    }

    /// Sends one RPC op with automatic reconnect + idempotent CommandId retry on transport drop.
    pub(crate) fn call(&mut self, op: Op) -> Result<ReplyBody> {
        let command_id = CommandId::random();
        let reply = match self.stream0.call_with_id(command_id, op.clone()) {
            Ok(reply) => reply,
            Err(first_err) => {
                if self.reconnect_with_backoff().is_err() {
                    return Err(first_err);
                }
                self.stream0.call_with_id(command_id, op)?
            }
        };
        if reply.seq > self.last_seq {
            self.last_seq = reply.seq;
        }
        match reply.result {
            Ok(body) => Ok(body),
            Err(rpc_err) => Err(anyhow!(
                "daemon error ({:?}): {}",
                rpc_err.code,
                rpc_err.message
            )),
        }
    }

    /// Fetches a complete [`StateSnapshot`] from the daemon.
    pub(crate) fn list_state(&mut self) -> Result<StateSnapshot> {
        match self.call(Op::ListState)? {
            ReplyBody::State(snapshot) => {
                if snapshot.seq > self.last_seq {
                    self.last_seq = snapshot.seq;
                }
                self.needs_resync = false;
                Ok(*snapshot)
            }
            other => bail!("unexpected reply to ListState: {other:?}"),
        }
    }

    /// Waits up to `timeout` for the next sequenced Stream 0 [`Event`],
    /// automatically reconnecting with `after_seq` catch-up (and cursorless
    /// fallback on expired cursors) if the transport drops, or signalling a
    /// snapshot resync whenever the bounded event queue overflowed.
    pub(crate) fn next_event(&mut self, timeout: Duration) -> Result<NextEvent> {
        if self.stream0.take_events_dropped() || std::mem::take(&mut self.needs_resync) {
            return Ok(NextEvent::Reconnected);
        }
        match self.stream0.next_event(timeout) {
            Ok(Some(event)) => {
                if event.seq > self.last_seq {
                    self.last_seq = event.seq;
                }
                Ok(NextEvent::Event(event))
            }
            Ok(None) => Ok(NextEvent::Timeout),
            Err(err) => {
                if self.reconnect_with_backoff().is_ok() {
                    self.needs_resync = false;
                    Ok(NextEvent::Reconnected)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Opens a raw `holder_protocol` byte stream to `terminal_id`.
    pub(crate) fn open_pty_stream(&mut self, terminal_id: &TerminalId) -> Result<StreamPair> {
        if self.stream0.is_disconnected() {
            self.reconnect_with_backoff()?;
        }
        match &self.backend {
            TransportBackend::Local { paths } => {
                let socket = paths.pty_socket_path(terminal_id)?;
                let conn = Connection::connect(&socket, CONNECT_TIMEOUT).with_context(|| {
                    format!(
                        "could not connect to PTY holder for `{}` at {}",
                        terminal_id.as_str(),
                        socket.display()
                    )
                })?;
                Ok(StreamPair::from_connection(conn)?)
            }
            TransportBackend::Remote { conn, .. } => {
                let stream = conn.open_terminal(terminal_id)?;
                Ok(StreamPair::from_v3(stream))
            }
        }
    }

    /// Opens a `sheprd_chat_protocol` byte stream to `endpoint_id`.
    pub(crate) fn open_chat_stream(&mut self, endpoint_id: &EndpointId) -> Result<StreamPair> {
        if self.stream0.is_disconnected() {
            self.reconnect_with_backoff()?;
        }
        match &self.backend {
            TransportBackend::Local { .. } => {
                let address =
                    sheprd_chat_protocol::endpoint_address(endpoint_id).ok_or_else(|| {
                        anyhow!("no private endpoint directory available for chat `{endpoint_id}`")
                    })?;
                let conn = Connection::connect(&address, CONNECT_TIMEOUT).with_context(|| {
                    format!(
                        "could not connect to chat endpoint `{endpoint_id}` at {}",
                        address.display()
                    )
                })?;
                Ok(StreamPair::from_connection(conn)?)
            }
            TransportBackend::Remote { conn, .. } => {
                let stream = conn.open_chat(endpoint_id)?;
                Ok(StreamPair::from_v3(stream))
            }
        }
    }

    /// Reconnects the underlying Stream 0 transport with exponential backoff and
    /// `after_seq` catch-up so sequence gaps are avoided across transient drops.
    /// If the daemon rejects an expired or out-of-range cursor before `Welcome`,
    /// immediately retries without a cursor and flags a full state resync.
    pub(crate) fn reconnect_with_backoff(&mut self) -> Result<()> {
        let mut after_seq = Some(self.last_seq);
        let mut last_error = anyhow!("reconnect failed");
        for attempt in 0..MAX_RECONNECT_ATTEMPTS {
            if attempt > 0 {
                thread::sleep(backoff_delay(attempt - 1));
            }
            match self.try_connect_stream0(after_seq) {
                Ok(stream0) => {
                    self.install_reconnected_stream0(stream0, after_seq.is_none());
                    return Ok(());
                }
                Err(HandshakeError::ClosedBeforeWelcome(_)) if after_seq.is_some() => {
                    // The daemon rejected an expired or out-of-range `after_seq`
                    // cursor before sending `Welcome`: immediately retry without
                    // a cursor so callers recover via `ListState`.
                    after_seq = None;
                    match self.try_connect_stream0(None) {
                        Ok(stream0) => {
                            self.install_reconnected_stream0(stream0, true);
                            return Ok(());
                        }
                        Err(retry_err) => last_error = retry_err.into_anyhow(),
                    }
                }
                Err(err) => last_error = err.into_anyhow(),
            }
        }
        Err(last_error)
    }

    fn install_reconnected_stream0(&mut self, stream0: StreamZero, cursor_reset: bool) {
        if cursor_reset || stream0.welcome.seq > self.last_seq {
            self.last_seq = stream0.welcome.seq;
        }
        self.stream0 = stream0;
        self.needs_resync = true;
    }

    fn try_connect_stream0(
        &mut self,
        after_seq: Option<u64>,
    ) -> std::result::Result<StreamZero, HandshakeError> {
        match &mut self.backend {
            TransportBackend::Local { paths } => {
                crate::daemon::ensure_running(paths)
                    .map_err(|err| HandshakeError::Other(err.into()))?;
                let socket = paths
                    .daemon_socket_path()
                    .map_err(|err| HandshakeError::Other(err.into()))?;
                let conn = Connection::connect(&socket, CONNECT_TIMEOUT)
                    .map_err(|err| HandshakeError::Other(err.into()))?;
                let pair = StreamPair::from_connection(conn)
                    .map_err(|err| HandshakeError::Other(err.into()))?;
                StreamZero::handshake_with_kind(pair, after_seq)
            }
            TransportBackend::Remote { options, conn } => {
                let new_conn = SshConnection::spawn(options).map_err(HandshakeError::Other)?;
                let pair = StreamPair::from_v3(new_conn.stream_zero());
                let stream0 = StreamZero::handshake_with_kind(pair, after_seq)?;
                *conn = new_conn;
                Ok(stream0)
            }
        }
    }
}
