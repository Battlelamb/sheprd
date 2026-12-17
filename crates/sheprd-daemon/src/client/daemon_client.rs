//! Blocking Stream 0 RPC + sequenced event client for `sheprd-acp daemon`.

use std::{
    collections::{BTreeMap, HashMap},
    io::{BufReader, BufWriter, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, TrySendError, bounded};
use sheprd_chat_protocol::{Agent, ClientKind, CommandId, EndpointId, thread::ThreadId};
use sheprd_session::spaces::{Edit, Spaces};

use crate::{
    Error, Result,
    client::{
        mux_v3::MuxV3Client,
        transport::{
            ByteStream, LocalStreamOpener, MuxStreamOpener, StreamOpener, connect_local_daemon,
        },
    },
    paths::DaemonPaths,
    protocol::{
        BootPolicy, ChatRecord, ClientFrame, DaemonInfoSnapshot, Event, Hello, Op, REVISION, Reply,
        ReplyBody, Request, ServerFrame, StateSnapshot, TerminalId, TerminalRecord, VERSION,
        Welcome, read_frame, write_frame,
    },
};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const SUBSCRIBER_QUEUE: usize = 512;

/// Options controlling how [`DaemonClient`] connects to a local daemon.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub client: ClientKind,
    /// When `true`, automatically spawns `sheprd-acp daemon serve` if no daemon
    /// is currently listening on the target socket.
    pub auto_start: bool,
    /// Explicit path to the `sheprd-acp` binary used for auto-start (defaults
    /// to sibling `sheprd-acp` or `PATH`).
    pub binary: Option<PathBuf>,
    /// Maximum wait for initial connect / auto-start readiness.
    pub connect_timeout: Duration,
    /// Maximum wait for one Stream 0 RPC reply.
    pub rpc_timeout: Duration,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            client: ClientKind::Gui,
            auto_start: true,
            binary: None,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            rpc_timeout: DEFAULT_RPC_TIMEOUT,
        }
    }
}

/// Parameters for [`DaemonClient::spawn_terminal`].
#[derive(Clone, Debug, Default)]
pub struct SpawnTerminalRequest {
    pub workspace_id: Option<String>,
    pub cwd: String,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    pub boot_policy: BootPolicy,
    pub label: Option<String>,
    pub labels: BTreeMap<String, String>,
}

/// Parameters for [`DaemonClient::create_chat`].
#[derive(Clone, Debug)]
pub struct CreateChatRequest {
    pub workspace_id: Option<String>,
    pub cwd: String,
    pub agent: Agent,
    pub model: Option<String>,
    pub mode: Option<String>,
    pub auto_accept: bool,
    pub prompt: Option<String>,
    pub title: Option<String>,
    pub resume_session_id: Option<String>,
    pub continue_from: Option<String>,
    pub find_file: Option<String>,
}

struct SubscriberSlot {
    tx: Sender<Event>,
    missed: Arc<AtomicBool>,
}

struct Inner {
    welcome: Welcome,
    connect_timeout: Duration,
    rpc_timeout: Duration,
    writer: Mutex<BufWriter<Box<dyn Write + Send>>>,
    closer: Arc<dyn Fn() + Send + Sync>,
    opener: Arc<dyn StreamOpener>,
    pending: Mutex<HashMap<CommandId, Sender<Result<Reply>>>>,
    subscribers: Mutex<HashMap<u64, SubscriberSlot>>,
    next_sub_id: AtomicU64,
    connected: AtomicBool,
    _mux: Option<Arc<MuxV3Client>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.connected.store(false, Ordering::Release);
        (self.closer)();
    }
}

/// Blocking, cheaply cloneable client to one `sheprd-acp daemon` instance
/// (either local via `private_endpoint` or remote via `multiplex` v3).
#[derive(Clone)]
pub struct DaemonClient {
    inner: Arc<Inner>,
}

impl DaemonClient {
    /// Connects to the user's default local `sheprd-acp daemon`.
    pub fn connect_default(options: ConnectOptions) -> Result<Self> {
        let paths = DaemonPaths::discover()?;
        Self::connect_local(paths, options)
    }

    /// Connects to a local `sheprd-acp daemon` anchored at `paths`.
    pub fn connect_local(paths: DaemonPaths, options: ConnectOptions) -> Result<Self> {
        let stream = connect_local_daemon(
            &paths,
            options.auto_start,
            options.binary.as_deref(),
            options.connect_timeout,
        )?;
        let opener: Arc<dyn StreamOpener> = Arc::new(LocalStreamOpener::new(paths));
        Self::from_stream(
            stream,
            opener,
            options.client,
            options.connect_timeout,
            options.rpc_timeout,
            None,
        )
    }

    /// Connects to a remote `sheprd-acp daemon` over an active `multiplex` v3
    /// connection (`SHEPRD_CHAT_MUX_VERSION=3`).
    pub fn connect_mux_v3(mux: Arc<MuxV3Client>, client: ClientKind) -> Result<Self> {
        let stream = ByteStream::from_mux_stream(mux.stream_zero());
        let opener: Arc<dyn StreamOpener> = Arc::new(MuxStreamOpener::new(Arc::clone(&mux)));
        Self::from_stream(
            stream,
            opener,
            client,
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_RPC_TIMEOUT,
            Some(mux),
        )
    }

    /// Connects over a pre-opened Stream 0 [`ByteStream`] and custom [`StreamOpener`].
    pub fn connect_stream(
        stream: ByteStream,
        opener: Arc<dyn StreamOpener>,
        client: ClientKind,
    ) -> Result<Self> {
        Self::from_stream(
            stream,
            opener,
            client,
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_RPC_TIMEOUT,
            None,
        )
    }

    fn from_stream(
        stream: ByteStream,
        opener: Arc<dyn StreamOpener>,
        client: ClientKind,
        handshake_timeout: Duration,
        rpc_timeout: Duration,
        mux: Option<Arc<MuxV3Client>>,
    ) -> Result<Self> {
        let closer = stream.closer;
        let mut reader = BufReader::new(stream.reader);
        let mut writer = BufWriter::new(stream.writer);
        let hello = ClientFrame::Hello(Hello {
            client,
            version: VERSION,
            revision: REVISION,
            after_seq: None,
        });
        if let Err(err) = write_frame(&mut writer, &hello) {
            (closer)();
            return Err(err);
        }

        // Bound the initial Welcome read with `handshake_timeout`, closing the
        // stream immediately on timeout so a stalled daemon cannot hang callers.
        let (welcome_tx, welcome_rx) = bounded(1);
        let spawn_res = thread::Builder::new()
            .name("sheprd-daemon-hello".into())
            .spawn(move || {
                let res = match read_frame::<_, ServerFrame>(&mut reader) {
                    Ok(Some(ServerFrame::Welcome(welcome))) => Ok((welcome, reader)),
                    Ok(Some(_)) => Err(Error::UnexpectedReply),
                    Ok(None) => Err(Error::Disconnected),
                    Err(err) => Err(err),
                };
                let _ = welcome_tx.send(res);
            });
        if let Err(err) = spawn_res {
            (closer)();
            return Err(err.into());
        }
        let (welcome, mut reader) = match welcome_rx.recv_timeout(handshake_timeout) {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                (closer)();
                return Err(err);
            }
            Err(RecvTimeoutError::Timeout) => {
                (closer)();
                return Err(Error::Timeout);
            }
            Err(RecvTimeoutError::Disconnected) => {
                (closer)();
                return Err(Error::Disconnected);
            }
        };
        if welcome.version != VERSION {
            (closer)();
            return Err(Error::UnsupportedProtocolVersion {
                found: welcome.version,
                supported: VERSION,
            });
        }

        let inner = Arc::new(Inner {
            welcome,
            connect_timeout: handshake_timeout,
            rpc_timeout,
            writer: Mutex::new(writer),
            closer,
            opener,
            pending: Mutex::new(HashMap::new()),
            subscribers: Mutex::new(HashMap::new()),
            next_sub_id: AtomicU64::new(1),
            connected: AtomicBool::new(true),
            _mux: mux,
        });

        let weak = Arc::downgrade(&inner);
        thread::Builder::new()
            .name("sheprd-daemon-rx".into())
            .spawn(move || {
                loop {
                    let frame = match read_frame::<_, ServerFrame>(&mut reader) {
                        Ok(Some(frame)) => frame,
                        Ok(None) | Err(_) => break,
                    };
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    match frame {
                        ServerFrame::Reply(reply) => {
                            let waiter = inner
                                .pending
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .remove(&reply.id);
                            if let Some(tx) = waiter {
                                let _ = tx.send(Ok(reply));
                            }
                        }
                        ServerFrame::Event(event) => {
                            let subs = inner
                                .subscribers
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            for slot in subs.values() {
                                match slot.tx.try_send(event.clone()) {
                                    Ok(()) => {}
                                    Err(TrySendError::Full(_)) => {
                                        slot.missed.store(true, Ordering::Release);
                                    }
                                    Err(TrySendError::Disconnected(_)) => {}
                                }
                            }
                        }
                        ServerFrame::Welcome(_) => {}
                    }
                }
                if let Some(inner) = weak.upgrade() {
                    inner.connected.store(false, Ordering::Release);
                    let waiters: Vec<_> = inner
                        .pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .drain()
                        .map(|(_, tx)| tx)
                        .collect();
                    for tx in waiters {
                        let _ = tx.send(Err(Error::Disconnected));
                    }
                    inner
                        .subscribers
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clear();
                }
            })?;

        Ok(Self { inner })
    }

    pub fn welcome(&self) -> &Welcome {
        &self.inner.welcome
    }

    pub fn connect_timeout(&self) -> Duration {
        self.inner.connect_timeout
    }

    pub fn is_connected(&self) -> bool {
        self.inner.connected.load(Ordering::Acquire)
    }

    /// Immediately closes Stream 0 and any underlying `multiplex` v3 streams
    /// without blocking on child-process reaping, so cloned handles (e.g. open
    /// terminal panes) stop sending to a superseded host right away.
    pub fn close(&self) {
        self.inner.connected.store(false, Ordering::Release);
        (self.inner.closer)();
        if let Some(mux) = &self.inner._mux {
            mux.close_nonblocking();
        }
    }

    /// Sends one Stream 0 RPC request and waits for its matching [`Reply`].
    pub fn request(&self, op: Op) -> Result<Reply> {
        if !self.is_connected() {
            return Err(Error::Disconnected);
        }
        let id = CommandId::random();
        let (tx, rx) = bounded(1);
        self.inner
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, tx);

        let frame = ClientFrame::Request(Request { id, op });
        let write_result = {
            let mut writer = self
                .inner
                .writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            write_frame(&mut *writer, &frame)
        };
        if let Err(error) = write_result {
            self.inner
                .pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&id);
            return Err(error);
        }

        match rx.recv_timeout(self.inner.rpc_timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                self.inner
                    .pending
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&id);
                Err(Error::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(Error::Disconnected),
        }
    }

    fn call(&self, op: Op) -> Result<ReplyBody> {
        let reply = self.request(op)?;
        reply.result.map_err(|err| Error::Rpc {
            code: err.code,
            message: err.message,
        })
    }

    pub fn ping(&self) -> Result<()> {
        match self.call(Op::Ping)? {
            ReplyBody::Pong => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn info(&self) -> Result<DaemonInfoSnapshot> {
        match self.call(Op::Info)? {
            ReplyBody::Info(info) => Ok(*info),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn list_state(&self) -> Result<StateSnapshot> {
        match self.call(Op::ListState)? {
            ReplyBody::State(state) => Ok(*state),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn spaces_get(&self) -> Result<(Spaces, u64)> {
        let state = self.list_state()?;
        Ok((state.spaces, state.spaces_version))
    }

    pub fn spaces_edit(&self, edits: &[Edit]) -> Result<(Spaces, u64)> {
        match self.call(Op::EditSpaces {
            edits: edits.to_vec(),
        })? {
            ReplyBody::Spaces { version, spaces } => Ok((*spaces, version)),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn spawn_terminal(&self, req: SpawnTerminalRequest) -> Result<TerminalRecord> {
        match self.call(Op::SpawnTerminal {
            workspace_id: req.workspace_id,
            cwd: req.cwd,
            argv: req.argv,
            env: req.env,
            cols: req.cols,
            rows: req.rows,
            boot_policy: req.boot_policy,
            label: req.label,
            labels: req.labels,
        })? {
            ReplyBody::Terminal(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn kill_terminal(&self, id: &TerminalId) -> Result<()> {
        match self.call(Op::KillTerminal { id: id.clone() })? {
            ReplyBody::Ok => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn resize_terminal(&self, id: &TerminalId, cols: u16, rows: u16) -> Result<TerminalRecord> {
        match self.call(Op::ResizeTerminal {
            id: id.clone(),
            cols,
            rows,
        })? {
            ReplyBody::Terminal(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn update_terminal_meta(
        &self,
        id: &TerminalId,
        boot_policy: Option<BootPolicy>,
        label: Option<Option<String>>,
    ) -> Result<TerminalRecord> {
        match self.call(Op::UpdateTerminalMeta {
            id: id.clone(),
            boot_policy,
            label,
        })? {
            ReplyBody::Terminal(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn capture_terminal(&self, id: &TerminalId, max_bytes: Option<usize>) -> Result<Vec<u8>> {
        match self.call(Op::CaptureTerminal {
            id: id.clone(),
            max_bytes,
        })? {
            ReplyBody::Capture { bytes } => Ok(bytes),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn send_terminal_input(&self, id: &TerminalId, bytes: Vec<u8>) -> Result<()> {
        match self.call(Op::SendTerminalInput {
            id: id.clone(),
            bytes,
        })? {
            ReplyBody::Ok => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn create_chat(&self, req: CreateChatRequest) -> Result<ChatRecord> {
        match self.call(Op::CreateChat {
            workspace_id: req.workspace_id,
            cwd: req.cwd,
            agent: req.agent,
            model: req.model,
            mode: req.mode,
            auto_accept: req.auto_accept,
            prompt: req.prompt,
            title: req.title,
            resume_session_id: req.resume_session_id,
            continue_from: req.continue_from,
            find_file: req.find_file,
        })? {
            ReplyBody::Chat(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn rename_chat(&self, thread_id: ThreadId, title: Option<String>) -> Result<ChatRecord> {
        match self.call(Op::RenameChat { thread_id, title })? {
            ReplyBody::Chat(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn wake_chat(&self, thread_id: ThreadId) -> Result<ChatRecord> {
        match self.call(Op::WakeChat { thread_id })? {
            ReplyBody::Chat(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn archive_chat(&self, thread_id: ThreadId) -> Result<()> {
        match self.call(Op::ArchiveChat { thread_id })? {
            ReplyBody::Ok => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn delete_chat(&self, thread_id: ThreadId) -> Result<()> {
        match self.call(Op::DeleteChat { thread_id })? {
            ReplyBody::Ok => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn set_chat_auto_continue(&self, thread_id: ThreadId, enabled: bool) -> Result<ChatRecord> {
        match self.call(Op::SetChatAutoContinue { thread_id, enabled })? {
            ReplyBody::Chat(record) => Ok(*record),
            _ => Err(Error::UnexpectedReply),
        }
    }

    pub fn drain_and_reload(&self) -> Result<()> {
        match self.call(Op::DrainAndReload)? {
            ReplyBody::Ok => Ok(()),
            _ => Err(Error::UnexpectedReply),
        }
    }

    /// Returns a complete [`StateSnapshot`] and a gapless [`DaemonSubscription`]
    /// delivering every subsequent [`Event`] with `seq > snapshot.seq`.
    pub fn subscribe(&self) -> Result<(StateSnapshot, DaemonSubscription)> {
        if !self.is_connected() {
            return Err(Error::Disconnected);
        }
        let (tx, rx) = bounded(SUBSCRIBER_QUEUE);
        let missed = Arc::new(AtomicBool::new(false));
        let sub_id = self.inner.next_sub_id.fetch_add(1, Ordering::Relaxed);
        self.inner
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                sub_id,
                SubscriberSlot {
                    tx,
                    missed: Arc::clone(&missed),
                },
            );

        match self.list_state() {
            Ok(snapshot) => {
                let seq = snapshot.seq;
                Ok((
                    snapshot,
                    DaemonSubscription {
                        inner: Arc::clone(&self.inner),
                        sub_id,
                        rx,
                        missed,
                        last_seq: seq,
                    },
                ))
            }
            Err(error) => {
                self.inner
                    .subscribers
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&sub_id);
                Err(error)
            }
        }
    }

    /// Opens a raw byte stream to a detached `pty-holder` for `id`.
    pub fn open_terminal_stream(&self, id: &TerminalId) -> Result<ByteStream> {
        self.inner.opener.open_terminal(id)
    }

    /// Opens a raw byte stream to a detached chat worker endpoint `id`.
    pub fn open_chat_stream(&self, id: &EndpointId) -> Result<ByteStream> {
        self.inner.opener.open_chat(id)
    }
}

/// Result of reading the next batch from a [`DaemonSubscription`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubscriptionBatch {
    Events(Vec<Event>),
    /// The subscriber queue overflowed; caller should resync via `list_state()`.
    Missed,
}

/// Gapless subscription to Stream 0 [`Event`]s after a [`StateSnapshot`].
pub struct DaemonSubscription {
    inner: Arc<Inner>,
    sub_id: u64,
    rx: Receiver<Event>,
    missed: Arc<AtomicBool>,
    last_seq: u64,
}

impl DaemonSubscription {
    pub fn last_seq(&self) -> u64 {
        self.last_seq
    }

    pub(crate) fn reset_seq(&mut self, seq: u64) {
        // Keep queued events above `seq` so changes arriving during resync are
        // not lost; `next_batch` skips any buffered events at or below `seq`.
        self.last_seq = seq;
    }

    /// Waits at most `timeout` for the next sequenced events, draining any
    /// additional already-queued events in the same batch.
    pub fn next_batch(&mut self, timeout: Duration) -> Result<SubscriptionBatch> {
        if self.missed.swap(false, Ordering::AcqRel) {
            return Ok(SubscriptionBatch::Missed);
        }
        let deadline = Instant::now() + timeout;
        let mut events = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(remaining) {
                Ok(event) => {
                    if event.seq > self.last_seq {
                        self.last_seq = event.seq;
                        events.push(event);
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Disconnected),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        loop {
            match self.rx.try_recv() {
                Ok(event) => {
                    if event.seq > self.last_seq {
                        self.last_seq = event.seq;
                        events.push(event);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if events.is_empty() {
                        return Err(Error::Disconnected);
                    }
                    break;
                }
            }
        }
        if self.missed.swap(false, Ordering::AcqRel) {
            return Ok(SubscriptionBatch::Missed);
        }
        Ok(SubscriptionBatch::Events(events))
    }
}

impl Drop for DaemonSubscription {
    fn drop(&mut self) {
        self.inner
            .subscribers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.sub_id);
    }
}
