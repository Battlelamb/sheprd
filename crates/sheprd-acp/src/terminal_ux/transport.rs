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
    _guard: StreamCloseGuard,
    welcome: Welcome,
}

impl StreamZero {
    fn handshake(pair: StreamPair, after_seq: Option<u64>) -> Result<Self> {
        let (reader, writer, guard) = pair.into_parts();
        let mut writer = BufWriter::new(writer);
        let hello = ClientFrame::Hello(Hello {
            client: ClientKind::Cli,
            version: PROTOCOL_VERSION,
            revision: PROTOCOL_REVISION,
            after_seq,
        });
        write_frame(&mut writer, &hello).context("failed to send Stream 0 Hello")?;

        let mut reader = BufReader::new(reader);
        let welcome = match read_frame::<_, ServerFrame>(&mut reader)
            .context("failed to read Stream 0 Welcome")?
        {
            Some(ServerFrame::Welcome(welcome)) => welcome,
            _ => bail!("daemon closed connection before sending Welcome"),
        };

        let (reply_tx, reply_rx) = bounded::<Reply>(REPLY_QUEUE);
        let (event_tx, event_rx) = bounded::<Event>(EVENT_QUEUE);
        let disconnected = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&disconnected);

        thread::Builder::new()
            .name("client-stream0-read".to_owned())
            .spawn(move || {
                read_stream_zero_loop(reader, reply_tx, event_tx);
                flag.store(true, Ordering::Release);
            })
            .context("failed to spawn Stream 0 reader thread")?;

        Ok(Self {
            writer: Mutex::new(writer),
            replies: reply_rx,
            events: event_rx,
            disconnected,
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

    fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }
}

fn read_stream_zero_loop(
    mut reader: BufReader<Box<dyn Read + Send>>,
    reply_tx: Sender<Reply>,
    event_tx: Sender<Event>,
) {
    while let Ok(Some(frame)) = read_frame::<_, ServerFrame>(&mut reader) {
        match frame {
            ServerFrame::Reply(reply) => {
                if reply_tx.send(reply).is_err() {
                    break;
                }
            }
            ServerFrame::Event(event) => {
                // Drop oldest event if consumer is temporarily behind, keeping stream alive.
                let _ = event_tx.try_send(event);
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
            host_label,
        })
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
                Ok(*snapshot)
            }
            other => bail!("unexpected reply to ListState: {other:?}"),
        }
    }

    /// Waits up to `timeout` for the next sequenced Stream 0 [`Event`],
    /// automatically reconnecting with `after_seq` catch-up if the transport drops.
    pub(crate) fn next_event(&mut self, timeout: Duration) -> Result<NextEvent> {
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
    pub(crate) fn reconnect_with_backoff(&mut self) -> Result<()> {
        let after_seq = Some(self.last_seq);
        let mut last_error = anyhow!("reconnect failed");
        for attempt in 0..MAX_RECONNECT_ATTEMPTS {
            if attempt > 0 {
                thread::sleep(backoff_delay(attempt - 1));
            }
            match &mut self.backend {
                TransportBackend::Local { paths } => {
                    if let Err(err) = crate::daemon::ensure_running(paths) {
                        last_error = err.into();
                        continue;
                    }
                    let socket = match paths.daemon_socket_path() {
                        Ok(path) => path,
                        Err(err) => {
                            last_error = err.into();
                            continue;
                        }
                    };
                    match Connection::connect(&socket, CONNECT_TIMEOUT)
                        .map_err(anyhow::Error::from)
                        .and_then(|c| Ok(StreamPair::from_connection(c)?))
                        .and_then(|pair| StreamZero::handshake(pair, after_seq))
                    {
                        Ok(stream0) => {
                            if stream0.welcome.seq > self.last_seq {
                                self.last_seq = stream0.welcome.seq;
                            }
                            self.stream0 = stream0;
                            return Ok(());
                        }
                        Err(err) => last_error = err,
                    }
                }
                TransportBackend::Remote { options, conn } => {
                    match SshConnection::spawn(options).and_then(|new_conn| {
                        let pair = StreamPair::from_v3(new_conn.stream_zero());
                        let stream0 = StreamZero::handshake(pair, after_seq)?;
                        Ok((new_conn, stream0))
                    }) {
                        Ok((new_conn, stream0)) => {
                            if stream0.welcome.seq > self.last_seq {
                                self.last_seq = stream0.welcome.seq;
                            }
                            *conn = new_conn;
                            self.stream0 = stream0;
                            return Ok(());
                        }
                        Err(err) => last_error = err,
                    }
                }
            }
        }
        Err(last_error)
    }
}
