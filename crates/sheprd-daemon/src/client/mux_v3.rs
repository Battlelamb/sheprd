//! Client-side `sheprd-acp multiplex` v3 framing over stdin/stdout (local or SSH).
//!
//! Stream `0` is pre-opened for `sheprd_daemon::protocol` (control RPC +
//! sequenced event stream); dynamic streams `1..N` carry a 1-byte [`StreamKind`]
//! prefix (`0x01` = chat `EndpointId`, `0x02` = terminal `TerminalId`) matching
//! `crates/sheprd-acp/src/multiplex/v3.rs`.

use std::{
    collections::{HashMap, VecDeque},
    io::{self, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{
    EndpointId,
    mux::{
        CloseReason, Error as MuxError, Features, Hello, MAGIC, MAX_DATA, MAX_STREAMS, Priority,
        StreamId, WINDOW,
    },
};

use crate::{
    Error, Result,
    protocol::{MULTIPLEX_V3, StreamKind, TerminalId},
};

/// Environment variable selecting `multiplex` v3 on the remote host.
pub const CHAT_MUX_VERSION_ENV: &str = "SHEPRD_CHAT_MUX_VERSION";

const HELLO_KIND: u8 = 1;
const OPEN_KIND: u8 = 2;
const DATA_KIND: u8 = 3;
const CREDIT_KIND: u8 = 4;
const CLOSE_KIND: u8 = 5;
const SET_PRIORITY_KIND: u8 = 6;

const HEADER_LEN: usize = 9;
const HELLO_LEN: usize = MAGIC.len() + 12;
const CREDIT_THRESHOLD: u32 = WINDOW / 4;
const READ_BUFFER: usize = 64 * 1024;

/// Dynamic stream target opened over `multiplex` v3.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    Chat(EndpointId),
    Terminal(TerminalId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Frame {
    Hello(Hello),
    Open {
        stream: StreamId,
        target: OpenTarget,
    },
    Data {
        stream: StreamId,
        bytes: Vec<u8>,
    },
    Credit {
        stream: StreamId,
        bytes: u32,
    },
    Close {
        stream: StreamId,
        reason: CloseReason,
    },
    SetPriority {
        stream: StreamId,
        priority: Priority,
    },
}

impl Frame {
    fn encode(&self, out: &mut Vec<u8>) -> std::result::Result<(), MuxError> {
        let start = out.len();
        let (kind, stream) = match self {
            Self::Hello(_) => (HELLO_KIND, 0),
            Self::Open { stream, .. } => (OPEN_KIND, *stream),
            Self::Data { stream, .. } => (DATA_KIND, *stream),
            Self::Credit { stream, .. } => (CREDIT_KIND, *stream),
            Self::Close { stream, .. } => (CLOSE_KIND, *stream),
            Self::SetPriority { stream, .. } => (SET_PRIORITY_KIND, *stream),
        };
        out.push(kind);
        out.extend_from_slice(&stream.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        match self {
            Self::Hello(hello) => {
                out.extend_from_slice(&MAGIC);
                out.extend_from_slice(&hello.version.to_le_bytes());
                out.extend_from_slice(&hello.max_streams.to_le_bytes());
                out.extend_from_slice(&hello.features.bits().to_le_bytes());
            }
            Self::Open { target, .. } => match target {
                OpenTarget::Chat(id) => {
                    out.push(StreamKind::Chat.tag());
                    out.extend_from_slice(id.as_str().as_bytes());
                }
                OpenTarget::Terminal(id) => {
                    out.push(StreamKind::Terminal.tag());
                    out.extend_from_slice(id.as_str().as_bytes());
                }
            },
            Self::Data { bytes, .. } => {
                if bytes.is_empty() || bytes.len() > MAX_DATA {
                    out.truncate(start);
                    return Err(MuxError::TooLarge(bytes.len()));
                }
                out.extend_from_slice(bytes);
            }
            Self::Credit { bytes, .. } => out.extend_from_slice(&bytes.to_le_bytes()),
            Self::Close { reason, .. } => out.push(close_reason_byte(*reason)),
            Self::SetPriority { priority, .. } => out.push(priority_byte(*priority)),
        }
        let len = out.len() - start - HEADER_LEN;
        let prefix = u32::try_from(len).map_err(|_| MuxError::TooLarge(len))?;
        out[start + 5..start + HEADER_LEN].copy_from_slice(&prefix.to_le_bytes());
        Ok(())
    }

    fn read_from(reader: &mut impl Read) -> std::result::Result<Option<Self>, MuxError> {
        let mut header = [0u8; HEADER_LEN];
        let mut filled = 0;
        while filled < HEADER_LEN {
            match reader.read(&mut header[filled..]) {
                Ok(0) if filled == 0 => return Ok(None),
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
                Ok(n) => filled += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        let kind = header[0];
        let stream = u32::from_le_bytes([header[1], header[2], header[3], header[4]]);
        let len = u32::from_le_bytes([header[5], header[6], header[7], header[8]]) as usize;
        if len > MAX_DATA {
            return Err(MuxError::TooLarge(len));
        }
        let malformed = || MuxError::Malformed(kind);
        let valid = match kind {
            HELLO_KIND => stream == 0 && len == HELLO_LEN,
            DATA_KIND => len > 0,
            CREDIT_KIND => len == 4,
            CLOSE_KIND | SET_PRIORITY_KIND => len == 1,
            OPEN_KIND => return Err(MuxError::Unexpected(OPEN_KIND)),
            _ => return Err(MuxError::UnknownKind(kind)),
        };
        if !valid {
            return Err(malformed());
        }
        let mut payload = vec![0u8; len];
        reader.read_exact(&mut payload)?;
        let word = |at: usize| {
            payload
                .get(at..at + 4)
                .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
                .map(u32::from_le_bytes)
        };
        Ok(Some(match kind {
            HELLO_KIND => {
                if payload.get(..MAGIC.len()) != Some(&MAGIC[..]) {
                    return Err(MuxError::NotMultiplexer);
                }
                let (Some(version), Some(max_streams), Some(bits)) = (
                    word(MAGIC.len()),
                    word(MAGIC.len() + 4),
                    word(MAGIC.len() + 8),
                ) else {
                    return Err(malformed());
                };
                Self::Hello(Hello {
                    version,
                    max_streams,
                    features: Features::from_bits(bits),
                })
            }
            DATA_KIND => Self::Data {
                stream,
                bytes: payload,
            },
            CREDIT_KIND => match word(0) {
                Some(bytes) if bytes > 0 => Self::Credit { stream, bytes },
                _ => return Err(malformed()),
            },
            CLOSE_KIND => Self::Close {
                stream,
                reason: close_reason_from_byte(payload[0]).ok_or_else(malformed)?,
            },
            SET_PRIORITY_KIND => Self::SetPriority {
                stream,
                priority: priority_from_byte(payload[0]).ok_or_else(malformed)?,
            },
            _ => return Err(MuxError::UnknownKind(kind)),
        }))
    }
}

fn close_reason_byte(reason: CloseReason) -> u8 {
    match reason {
        CloseReason::Ended => 0,
        CloseReason::Unreachable => 1,
        CloseReason::Limit => 2,
    }
}

fn close_reason_from_byte(byte: u8) -> Option<CloseReason> {
    Some(match byte {
        0 => CloseReason::Ended,
        1 => CloseReason::Unreachable,
        2 => CloseReason::Limit,
        _ => return None,
    })
}

fn priority_byte(priority: Priority) -> u8 {
    match priority {
        Priority::Background => 0,
        Priority::High => 1,
    }
}

fn priority_from_byte(byte: u8) -> Option<Priority> {
    Some(match byte {
        0 => Priority::Background,
        1 => Priority::High,
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    Clean,
    Failed,
}

struct Entry {
    inbound: VecDeque<u8>,
    credit: u32,
    outstanding: u32,
    grant: u32,
    remote: Option<CloseReason>,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            inbound: VecDeque::new(),
            credit: WINDOW,
            outstanding: 0,
            grant: 0,
            remote: None,
        }
    }
}

struct State {
    streams: HashMap<StreamId, Entry>,
    out: VecDeque<Frame>,
    last_id: StreamId,
    max_streams: usize,
    hello: Option<Hello>,
    hello_error: Option<MuxError>,
    ended: Option<End>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_for<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, time)
            .map_or_else(|error| error.into_inner().0, |(state, _)| state)
    }
}

/// Optional child process backing a [`MuxV3Client`] (e.g. `ssh <host> ...`).
/// Dropping closes only the transport relay; the remote daemon and its holders
/// keep running.
pub struct MuxV3Child {
    child: Mutex<Option<Child>>,
    lease: Mutex<Option<Box<dyn std::any::Any + Send + Sync>>>,
}

impl MuxV3Child {
    fn new(child: Child, lease: Option<Box<dyn std::any::Any + Send + Sync>>) -> Self {
        Self {
            child: Mutex::new(Some(child)),
            lease: Mutex::new(lease),
        }
    }

    fn terminate(&self) {
        if let Some(mut child) = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(
            self.lease
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }
}

impl Drop for MuxV3Child {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[derive(Clone)]
struct MuxV3Worker {
    shared: Arc<Shared>,
}

/// Client side of a `sheprd-acp multiplex` v3 connection.
#[derive(Clone)]
pub struct MuxV3Client {
    shared: Arc<Shared>,
    _child: Option<Arc<MuxV3Child>>,
}

/// One multiplexed byte stream inside [`MuxV3Client`] (Stream `0` or a dynamic
/// Chat/Terminal stream).
#[derive(Clone)]
pub struct MuxV3Stream {
    shared: Arc<Shared>,
    id: StreamId,
}

impl MuxV3Client {
    /// Connects a v3 multiplexer over arbitrary byte streams (e.g. pipes, SSH
    /// channels, or in-memory test channels) and waits for the host's v3 `Hello`.
    pub fn connect_io(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        hello_timeout: Duration,
    ) -> Result<Self> {
        Self::start(reader, writer, None, hello_timeout)
    }

    /// Spawns `command` (configured to run `sheprd-acp multiplex` with
    /// `SHEPRD_CHAT_MUX_VERSION=3`) and connects over its stdin/stdout.
    pub fn spawn_command(command: Command, hello_timeout: Duration) -> Result<Self> {
        Self::spawn_command_with_lease(command, hello_timeout, None)
    }

    /// Like [`Self::spawn_command`], keeping an opaque transport `lease` (such
    /// as a shared SSH channel guard) alive until the child is reaped.
    pub fn spawn_command_with_lease(
        mut command: Command,
        hello_timeout: Duration,
        lease: Option<Box<dyn std::any::Any + Send + Sync>>,
    ) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or(Error::Disconnected)?;
        let stdout = child.stdout.take().ok_or(Error::Disconnected)?;
        let guard = Arc::new(MuxV3Child::new(child, lease));
        Self::start(stdout, stdin, Some(guard), hello_timeout)
    }

    fn start(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        child: Option<Arc<MuxV3Child>>,
        hello_timeout: Duration,
    ) -> Result<Self> {
        let mut streams = HashMap::new();
        streams.insert(0, Entry::default());
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                streams,
                out: VecDeque::new(),
                last_id: 0,
                max_streams: MAX_STREAMS,
                hello: None,
                hello_error: None,
                ended: None,
            }),
            changed: Condvar::new(),
        });
        let client = Self {
            shared: Arc::clone(&shared),
            _child: child,
        };

        let sender = MuxV3Worker {
            shared: Arc::clone(&shared),
        };
        if let Err(err) = thread::Builder::new()
            .name("sheprd-daemon-mux3-out".into())
            .spawn(move || {
                let _ = sender.send_loop(writer);
                sender.end(End::Clean);
            })
        {
            client.shutdown();
            return Err(err.into());
        }

        let receiver = MuxV3Worker {
            shared: Arc::clone(&shared),
        };
        if let Err(err) = thread::Builder::new()
            .name("sheprd-daemon-mux3-in".into())
            .spawn(move || {
                receiver.receive_loop(reader);
            })
        {
            client.shutdown();
            return Err(err.into());
        }

        if let Err(err) = client.wait_hello(hello_timeout) {
            client.shutdown();
            return Err(err);
        }
        Ok(client)
    }

    /// Returns the pre-opened Stream `0` handle (daemon control RPC + events).
    pub fn stream_zero(&self) -> MuxV3Stream {
        MuxV3Stream {
            shared: Arc::clone(&self.shared),
            id: 0,
        }
    }

    /// Opens a dynamic stream `1..N` targeting a chat endpoint or PTY holder.
    pub fn open(&self, target: OpenTarget) -> Result<MuxV3Stream> {
        let mut state = self.shared.lock();
        if state.ended.is_some() {
            return Err(MuxError::Ended.into());
        }
        if state.hello.is_none() {
            return Err(MuxError::Unexpected(OPEN_KIND).into());
        }
        let open_count = state.streams.keys().filter(|id| **id != 0).count();
        if open_count >= state.max_streams {
            return Err(MuxError::Limit.into());
        }
        let id = state.last_id.checked_add(1).ok_or(MuxError::Limit)?;
        state.last_id = id;
        state.streams.insert(id, Entry::default());
        state.out.push_back(Frame::Open { stream: id, target });
        drop(state);
        self.shared.changed.notify_all();
        Ok(MuxV3Stream {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    /// Whether the underlying multiplexed connection is still live.
    pub fn is_alive(&self) -> bool {
        self.shared.lock().ended.is_none()
    }

    /// Marks the multiplexed connection ended without waiting on any child
    /// process, so callers on a UI thread can immediately stop all stream I/O
    /// before retiring the child off-thread.
    pub fn close_nonblocking(&self) {
        let mut state = self.shared.lock();
        state.ended.get_or_insert(End::Clean);
        state.out.clear();
        drop(state);
        self.shared.changed.notify_all();
    }

    /// Closes the multiplexed connection cleanly and terminates any owned child.
    pub fn shutdown(&self) {
        self.close_nonblocking();
        if let Some(child) = &self._child {
            child.terminate();
        }
    }

    fn wait_hello(&self, timeout: Duration) -> Result<Hello> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            if let Some(hello) = state.hello {
                return Ok(hello);
            }
            if state.ended.is_some() {
                let err = state.hello_error.take().unwrap_or(MuxError::NotMultiplexer);
                return Err(err.into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(MuxError::Timeout.into());
            }
            state = self.shared.wait_for(state, left);
        }
    }
}

impl MuxV3Worker {
    fn send_loop(&self, mut writer: impl Write) -> std::result::Result<(), MuxError> {
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let (frame, more) = {
                let mut state = self.shared.lock();
                let frame = loop {
                    if state.ended.is_some() {
                        return Ok(());
                    }
                    if let Some(frame) = state.out.pop_front() {
                        break frame;
                    }
                    state = self.shared.wait(state);
                };
                let more = !state.out.is_empty();
                (frame, more)
            };
            frame.encode(&mut bytes)?;
            let written = writer
                .write_all(&bytes)
                .and_then(|()| if more { Ok(()) } else { writer.flush() });
            if let Err(error) = written {
                self.end(End::Failed);
                return Err(error.into());
            }
        }
    }

    fn receive_loop(&self, reader: impl Read) {
        let mut reader = BufReader::with_capacity(READ_BUFFER, reader);
        let result = loop {
            match Frame::read_from(&mut reader) {
                Ok(Some(frame)) => {
                    if let Err(error) = self.apply(frame) {
                        break Err(error);
                    }
                }
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            }
        };
        match result {
            Ok(()) => self.end(End::Clean),
            Err(error) => {
                let mut state = self.shared.lock();
                if state.hello.is_none() && state.hello_error.is_none() {
                    state.hello_error = Some(error);
                }
                state.ended.get_or_insert(End::Failed);
                state.out.clear();
                drop(state);
                self.shared.changed.notify_all();
            }
        }
    }

    fn apply(&self, frame: Frame) -> std::result::Result<(), MuxError> {
        let mut state = self.shared.lock();
        match frame {
            Frame::Hello(hello) => {
                if state.hello.is_some() {
                    return Err(MuxError::Unexpected(HELLO_KIND));
                }
                if hello.version != MULTIPLEX_V3 {
                    return Err(MuxError::Version(hello.version));
                }
                state.max_streams = state.max_streams.min(hello.max_streams as usize);
                state.hello = Some(hello);
            }
            Frame::Open { .. } => return Err(MuxError::Unexpected(OPEN_KIND)),
            Frame::Data { stream, bytes } => {
                let Some(entry) = state.streams.get_mut(&stream) else {
                    return Ok(());
                };
                let len = u32::try_from(bytes.len()).map_err(|_| MuxError::Credit(stream))?;
                match entry.outstanding.checked_add(len) {
                    Some(outstanding) if outstanding <= WINDOW && entry.remote.is_none() => {
                        entry.outstanding = outstanding;
                        entry.inbound.extend(bytes);
                    }
                    _ => return Err(MuxError::Credit(stream)),
                }
            }
            Frame::Credit { stream, bytes } => {
                let Some(entry) = state.streams.get_mut(&stream) else {
                    return Ok(());
                };
                match entry.credit.checked_add(bytes) {
                    Some(credit) if credit <= WINDOW => entry.credit = credit,
                    _ => return Err(MuxError::Credit(stream)),
                }
            }
            Frame::Close { stream, reason } => {
                if let Some(entry) = state.streams.get_mut(&stream) {
                    entry.remote.get_or_insert(reason);
                }
            }
            Frame::SetPriority { .. } => {}
        }
        drop(state);
        self.shared.changed.notify_all();
        Ok(())
    }

    fn end(&self, end: End) {
        let mut state = self.shared.lock();
        state.ended.get_or_insert(end);
        state.out.clear();
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl MuxV3Stream {
    pub fn close(&self) {
        self.close_with(CloseReason::Ended);
    }

    pub fn close_with(&self, reason: CloseReason) {
        let mut state = self.shared.lock();
        let Some(entry) = state.streams.remove(&self.id) else {
            return;
        };
        if entry.remote.is_none() && state.ended.is_none() {
            state.out.push_back(Frame::Close {
                stream: self.id,
                reason,
            });
        }
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Read for MuxV3Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut state = self.shared.lock();
        loop {
            let ended = state.ended;
            let Some(entry) = state.streams.get_mut(&self.id) else {
                return Ok(0);
            };
            if !entry.inbound.is_empty() {
                let read = entry.inbound.len().min(buffer.len());
                for (slot, byte) in buffer.iter_mut().zip(entry.inbound.drain(..read)) {
                    *slot = byte;
                }
                entry.grant = entry
                    .grant
                    .saturating_add(u32::try_from(read).unwrap_or(u32::MAX));
                if entry.grant >= CREDIT_THRESHOLD && ended.is_none() {
                    let bytes = std::mem::take(&mut entry.grant);
                    entry.outstanding = entry.outstanding.saturating_sub(bytes);
                    state.out.push_back(Frame::Credit {
                        stream: self.id,
                        bytes,
                    });
                    self.shared.changed.notify_all();
                }
                return Ok(read);
            }
            if let Some(reason) = entry.remote {
                return match reason {
                    CloseReason::Ended => Ok(0),
                    CloseReason::Unreachable => Err(io::ErrorKind::ConnectionRefused.into()),
                    CloseReason::Limit => Err(io::ErrorKind::QuotaExceeded.into()),
                };
            }
            match ended {
                Some(End::Clean) => return Ok(0),
                Some(End::Failed) => return Err(io::ErrorKind::ConnectionAborted.into()),
                None => state = self.shared.wait(state),
            }
        }
    }
}

impl Write for MuxV3Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let mut state = self.shared.lock();
        loop {
            let ended = state.ended.is_some();
            let entry = match state.streams.get_mut(&self.id) {
                Some(entry) if entry.remote.is_none() && !ended => entry,
                _ => return Err(io::ErrorKind::BrokenPipe.into()),
            };
            if entry.credit == 0 {
                state = self.shared.wait(state);
                continue;
            }
            let len = buffer
                .len()
                .min(MAX_DATA)
                .min(usize::try_from(entry.credit).unwrap_or(usize::MAX));
            entry.credit -= u32::try_from(len).unwrap_or(entry.credit);
            state.out.push_back(Frame::Data {
                stream: self.id,
                bytes: buffer[..len].to_vec(),
            });
            drop(state);
            self.shared.changed.notify_all();
            return Ok(len);
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
