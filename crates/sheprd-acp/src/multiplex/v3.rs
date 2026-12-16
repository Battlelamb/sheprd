//! Multiplexer protocol v3: reserves Stream `0` for `sheprd_daemon::protocol`
//! (control RPC + sequenced events bridged to `daemon.sock`) and prefixes
//! `OPEN` payloads on streams `1..N` with a 1-byte [`StreamKind`] tag
//! (`0x01` = chat `EndpointId`, `0x02` = terminal `TerminalId`).

use std::{
    collections::{HashMap, VecDeque},
    io::{self, BufReader, Read, Write},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{
    EndpointId,
    mux::{
        CloseReason, Error, Features, Hello, MAGIC, MAX_DATA, MAX_STREAMS, Priority, Result,
        StreamId, WINDOW,
    },
};
use sheprd_client::private_endpoint::Connection;
use sheprd_daemon::{
    paths::validate_path_id,
    protocol::{MULTIPLEX_V3, StreamKind, TerminalId},
};

const HELLO_KIND: u8 = 1;
const OPEN_KIND: u8 = 2;
const DATA_KIND: u8 = 3;
const CREDIT_KIND: u8 = 4;
const CLOSE_KIND: u8 = 5;
const SET_PRIORITY_KIND: u8 = 6;

const HEADER_LEN: usize = 9;
const HELLO_LEN: usize = MAGIC.len() + 12;
const ENDPOINT_LEN: usize = 32;
const CREDIT_THRESHOLD: u32 = WINDOW / 4;
const READ_BUFFER: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Target opened by a v3 `OPEN` frame (1-byte [`StreamKind`] + target ID).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OpenTarget {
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
    fn encode(&self, out: &mut Vec<u8>) -> Result<()> {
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
                    return Err(Error::TooLarge(bytes.len()));
                }
                out.extend_from_slice(bytes);
            }
            Self::Credit { bytes, .. } => out.extend_from_slice(&bytes.to_le_bytes()),
            Self::Close { reason, .. } => out.push(close_reason_byte(*reason)),
            Self::SetPriority { priority, .. } => out.push(priority_byte(*priority)),
        }
        let len = out.len() - start - HEADER_LEN;
        let prefix = u32::try_from(len).map_err(|_| Error::TooLarge(len))?;
        out[start + 5..start + HEADER_LEN].copy_from_slice(&prefix.to_le_bytes());
        Ok(())
    }

    fn read_from(reader: &mut impl Read) -> Result<Option<Self>> {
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
            return Err(Error::TooLarge(len));
        }
        let malformed = || Error::Malformed(kind);
        let valid = match kind {
            HELLO_KIND => stream == 0 && len == HELLO_LEN,
            OPEN_KIND => stream > 0 && len >= 2,
            DATA_KIND => len > 0,
            CREDIT_KIND => len == 4,
            CLOSE_KIND | SET_PRIORITY_KIND => len == 1,
            _ => return Err(Error::UnknownKind(kind)),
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
                    return Err(Error::NotMultiplexer);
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
            OPEN_KIND => {
                let tag = StreamKind::from_tag(payload[0]).ok_or_else(malformed)?;
                let body = std::str::from_utf8(&payload[1..]).map_err(|_| malformed())?;
                let target = match tag {
                    StreamKind::Chat => {
                        if body.len() != ENDPOINT_LEN {
                            return Err(malformed());
                        }
                        OpenTarget::Chat(body.parse().map_err(|_| malformed())?)
                    }
                    StreamKind::Terminal => {
                        let safe = validate_path_id(body).map_err(|_| malformed())?;
                        OpenTarget::Terminal(TerminalId::new(safe).map_err(|_| malformed())?)
                    }
                };
                Self::Open { stream, target }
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
            _ => return Err(Error::UnknownKind(kind)),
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
enum Role {
    Client,
    Host,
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
    priority: Priority,
    remote: Option<CloseReason>,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            inbound: VecDeque::new(),
            credit: WINDOW,
            outstanding: 0,
            grant: 0,
            priority: Priority::High,
            remote: None,
        }
    }
}

/// Three-lane outbound frame queue honoring [`Features::PRIORITY`]:
/// control (and Stream 0 daemon frames) > High-priority streams > Background streams.
#[derive(Default)]
struct OutQueue {
    control: VecDeque<Frame>,
    high: VecDeque<Frame>,
    background: VecDeque<Frame>,
}

impl OutQueue {
    fn push_control(&mut self, frame: Frame) {
        self.control.push_back(frame);
    }

    fn push_data(&mut self, priority: Priority, frame: Frame) {
        match priority {
            Priority::High => self.high.push_back(frame),
            Priority::Background => self.background.push_back(frame),
        }
    }

    /// Queues `Close` behind any pending `Data` frames for `stream` so the peer
    /// drains every queued byte before seeing stream closure (avoiding
    /// post-Close `Data` frames that would trigger `Error::Credit`).
    fn push_close(&mut self, stream: StreamId, priority: Priority, frame: Frame) {
        if stream == 0 {
            self.control.push_back(frame);
        } else {
            self.push_data(priority, frame);
        }
    }

    fn pop_next(&mut self) -> Option<Frame> {
        self.control
            .pop_front()
            .or_else(|| self.high.pop_front())
            .or_else(|| self.background.pop_front())
    }

    fn is_empty(&self) -> bool {
        self.control.is_empty() && self.high.is_empty() && self.background.is_empty()
    }

    fn clear(&mut self) {
        self.control.clear();
        self.high.clear();
        self.background.clear();
    }

    fn reprioritize(&mut self, stream: StreamId, priority: Priority) {
        let (from, to) = match priority {
            Priority::High => (&mut self.background, &mut self.high),
            Priority::Background => (&mut self.high, &mut self.background),
        };
        let mut kept = VecDeque::with_capacity(from.len());
        while let Some(frame) = from.pop_front() {
            if matches!(
                &frame,
                Frame::Data { stream: id, .. } | Frame::Close { stream: id, .. } if *id == stream
            ) {
                to.push_back(frame);
            } else {
                kept.push_back(frame);
            }
        }
        *from = kept;
    }
}

struct State {
    role: Role,
    streams: HashMap<StreamId, Entry>,
    out: OutQueue,
    accepted: VecDeque<(StreamId, OpenTarget)>,
    last_id: StreamId,
    max_streams: usize,
    hello: Option<Hello>,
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

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    fn wait_for<'a>(&self, state: MutexGuard<'a, State>, time: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, time)
            .map_or_else(|error| error.into_inner().0, |(state, _)| state)
    }
}

/// One side of a `multiplex` v3 session (with Stream `0` pre-opened for daemon control).
#[derive(Clone)]
pub(crate) struct V3Mux {
    shared: Arc<Shared>,
}

/// One multiplexed byte stream inside [`V3Mux`] (Stream `0` or a Chat/Terminal stream).
#[derive(Clone)]
pub(crate) struct V3Stream {
    shared: Arc<Shared>,
    id: StreamId,
}

impl V3Mux {
    pub(crate) fn host(max_streams: usize) -> Self {
        let mut streams = HashMap::new();
        // Stream 0 is pre-opened for `sheprd_daemon::protocol` (control RPC + events).
        streams.insert(0, Entry::default());
        let mut out = OutQueue::default();
        out.push_control(Frame::Hello(Hello {
            version: MULTIPLEX_V3,
            max_streams: u32::try_from(max_streams).unwrap_or(u32::MAX),
            features: Features::PRIORITY,
        }));
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    role: Role::Host,
                    streams,
                    out,
                    accepted: VecDeque::new(),
                    last_id: 0,
                    max_streams,
                    hello: None,
                    ended: None,
                }),
                changed: Condvar::new(),
            }),
        }
    }

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn client() -> Self {
        let mut streams = HashMap::new();
        streams.insert(0, Entry::default());
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    role: Role::Client,
                    streams,
                    out: OutQueue::default(),
                    accepted: VecDeque::new(),
                    last_id: 0,
                    max_streams: MAX_STREAMS,
                    hello: None,
                    ended: None,
                }),
                changed: Condvar::new(),
            }),
        }
    }

    /// Returns the pre-opened Stream `0` handle (daemon control channel).
    pub(crate) fn stream_zero(&self) -> V3Stream {
        V3Stream {
            shared: Arc::clone(&self.shared),
            id: 0,
        }
    }

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn wait_hello(&self, timeout: Duration) -> Result<Hello> {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            if let Some(hello) = state.hello {
                return Ok(hello);
            }
            if state.ended.is_some() {
                return Err(Error::NotMultiplexer);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Timeout);
            }
            state = self.shared.wait_for(state, left);
        }
    }

    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn open(&self, target: OpenTarget) -> Result<V3Stream> {
        let mut state = self.shared.lock();
        if state.ended.is_some() {
            return Err(Error::Ended);
        }
        if state.role != Role::Client || state.hello.is_none() {
            return Err(Error::Unexpected(OPEN_KIND));
        }
        // Stream 0 does not count against the dynamic open stream cap.
        let open_count = state.streams.keys().filter(|id| **id != 0).count();
        if open_count >= state.max_streams {
            return Err(Error::Limit);
        }
        let id = state.last_id.checked_add(1).ok_or(Error::Limit)?;
        state.last_id = id;
        state.streams.insert(id, Entry::default());
        state.out.push_control(Frame::Open { stream: id, target });
        drop(state);
        self.shared.changed.notify_all();
        Ok(V3Stream {
            shared: Arc::clone(&self.shared),
            id,
        })
    }

    pub(crate) fn accept(&self) -> Option<(OpenTarget, V3Stream)> {
        let mut state = self.shared.lock();
        loop {
            if state.ended.is_some() {
                return None;
            }
            if let Some((id, target)) = state.accepted.pop_front() {
                return Some((
                    target,
                    V3Stream {
                        shared: Arc::clone(&self.shared),
                        id,
                    },
                ));
            }
            state = self.shared.wait(state);
        }
    }

    pub(crate) fn send_loop(&self, mut writer: impl Write) -> Result<()> {
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let (frame, more) = {
                let mut state = self.shared.lock();
                let frame = loop {
                    if state.ended.is_some() {
                        return Ok(());
                    }
                    if let Some(frame) = state.out.pop_next() {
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

    pub(crate) fn receive_loop(&self, reader: impl Read) -> Result<()> {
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
        self.end(if result.is_ok() {
            End::Clean
        } else {
            End::Failed
        });
        result
    }

    fn apply(&self, frame: Frame) -> Result<()> {
        let mut state = self.shared.lock();
        let role = state.role;
        match frame {
            Frame::Hello(hello) => {
                if role != Role::Client || state.hello.is_some() {
                    return Err(Error::Unexpected(HELLO_KIND));
                }
                if hello.version != MULTIPLEX_V3 {
                    return Err(Error::Version(hello.version));
                }
                state.max_streams = state.max_streams.min(hello.max_streams as usize);
                state.hello = Some(hello);
            }
            Frame::Open { stream, target } => {
                if role != Role::Host {
                    return Err(Error::Unexpected(OPEN_KIND));
                }
                if stream <= state.last_id {
                    return Err(Error::Order(stream));
                }
                state.last_id = stream;
                let open_count = state.streams.keys().filter(|id| **id != 0).count();
                if open_count >= state.max_streams {
                    state.out.push_control(Frame::Close {
                        stream,
                        reason: CloseReason::Limit,
                    });
                } else {
                    state.streams.insert(stream, Entry::default());
                    state.accepted.push_back((stream, target));
                }
            }
            Frame::Data { stream, bytes } => {
                let Some(entry) = state.streams.get_mut(&stream) else {
                    return Ok(());
                };
                let len = u32::try_from(bytes.len()).map_err(|_| Error::Credit(stream))?;
                match entry.outstanding.checked_add(len) {
                    Some(outstanding) if outstanding <= WINDOW && entry.remote.is_none() => {
                        entry.outstanding = outstanding;
                        entry.inbound.extend(bytes);
                    }
                    _ => return Err(Error::Credit(stream)),
                }
            }
            Frame::Credit { stream, bytes } => {
                let Some(entry) = state.streams.get_mut(&stream) else {
                    return Ok(());
                };
                match entry.credit.checked_add(bytes) {
                    Some(credit) if credit <= WINDOW => entry.credit = credit,
                    _ => return Err(Error::Credit(stream)),
                }
            }
            Frame::Close { stream, reason } => {
                if let Some(entry) = state.streams.get_mut(&stream) {
                    entry.remote.get_or_insert(reason);
                }
            }
            Frame::SetPriority { stream, priority } => {
                if role != Role::Host {
                    return Err(Error::Unexpected(SET_PRIORITY_KIND));
                }
                if stream > 0
                    && let Some(entry) = state.streams.get_mut(&stream)
                    && entry.priority != priority
                {
                    entry.priority = priority;
                    state.out.reprioritize(stream, priority);
                }
            }
        }
        drop(state);
        self.shared.changed.notify_all();
        Ok(())
    }

    pub(crate) fn shutdown(&self) {
        self.end(End::Clean);
    }

    #[cfg(all(test, unix))]
    pub(super) fn pop_queued_stream_events_for_test(&self) -> Vec<(StreamId, &'static str)> {
        let mut state = self.shared.lock();
        let mut order = Vec::new();
        while let Some(frame) = state.out.pop_next() {
            match frame {
                Frame::Data { stream, .. } => order.push((stream, "data")),
                Frame::Close { stream, .. } => order.push((stream, "close")),
                _ => {}
            }
        }
        order
    }

    fn end(&self, end: End) {
        let mut state = self.shared.lock();
        state.ended.get_or_insert(end);
        state.out.clear();
        state.accepted.clear();
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl V3Stream {
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn set_priority(&self, priority: Priority) {
        if self.id == 0 {
            return;
        }
        let mut state = self.shared.lock();
        let Some(entry) = state.streams.get_mut(&self.id) else {
            return;
        };
        if entry.priority == priority {
            return;
        }
        entry.priority = priority;
        state.out.reprioritize(self.id, priority);
        if state.role == Role::Client && state.ended.is_none() {
            state.out.push_control(Frame::SetPriority {
                stream: self.id,
                priority,
            });
        }
        drop(state);
        self.shared.changed.notify_all();
    }

    pub(crate) fn close(&self) {
        self.close_with(CloseReason::Ended);
    }

    pub(crate) fn close_with(&self, reason: CloseReason) {
        let mut state = self.shared.lock();
        let Some(entry) = state.streams.remove(&self.id) else {
            return;
        };
        if entry.remote.is_none() && state.ended.is_none() {
            state.out.push_close(
                self.id,
                entry.priority,
                Frame::Close {
                    stream: self.id,
                    reason,
                },
            );
        }
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Read for V3Stream {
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
                    state.out.push_control(Frame::Credit {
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

impl Write for V3Stream {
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
            let priority = entry.priority;
            let len = buffer
                .len()
                .min(MAX_DATA)
                .min(usize::try_from(entry.credit).unwrap_or(usize::MAX));
            entry.credit -= u32::try_from(len).unwrap_or(entry.credit);
            let frame = Frame::Data {
                stream: self.id,
                bytes: buffer[..len].to_vec(),
            };
            if self.id == 0 {
                state.out.push_control(frame);
            } else {
                state.out.push_data(priority, frame);
            }
            drop(state);
            self.shared.changed.notify_all();
            return Ok(len);
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs the `multiplex` v3 host loop:
/// - Stream `0` bridges directly to `daemon_socket`
/// - Stream opens route `StreamKind::Chat` via `chat_address` and
///   `StreamKind::Terminal` via `terminal_address`.
pub(crate) fn serve(
    input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
    daemon_socket: Option<PathBuf>,
    chat_address: impl Fn(&EndpointId) -> Option<PathBuf>,
    terminal_address: impl Fn(&TerminalId) -> Option<PathBuf>,
) -> crate::Result<()> {
    let mux = V3Mux::host(MAX_STREAMS);
    let sender = mux.clone();
    thread::Builder::new()
        .name("sheprd-acp-mux3-out".into())
        .spawn(move || {
            let _ = sender.send_loop(output);
            sender.shutdown();
        })?;
    let receiver = mux.clone();
    thread::Builder::new()
        .name("sheprd-acp-mux3-in".into())
        .spawn(move || receiver.receive_loop(input))?;

    // Bridge reserved Stream 0 to `daemon.sock`.
    let stream_zero = mux.stream_zero();
    let closing_zero = stream_zero.clone();
    let spawned_zero = thread::Builder::new()
        .name("sheprd-acp-mux3-daemon".into())
        .spawn(move || carry_v3(daemon_socket, stream_zero));
    if spawned_zero.is_err() {
        closing_zero.close_with(CloseReason::Unreachable);
    }

    while let Some((target, stream)) = mux.accept() {
        let address = match &target {
            OpenTarget::Chat(endpoint) => chat_address(endpoint),
            OpenTarget::Terminal(terminal) => terminal_address(terminal),
        };
        let closing = stream.clone();
        let spawned = thread::Builder::new()
            .name("sheprd-acp-mux3-stream".into())
            .spawn(move || carry_v3(address, stream));
        if spawned.is_err() {
            closing.close_with(CloseReason::Unreachable);
        }
    }
    Ok(())
}

fn carry_v3(address: Option<PathBuf>, stream: V3Stream) {
    let parts = address
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        .and_then(|address| Connection::connect(&address, CONNECT_TIMEOUT))
        .and_then(Connection::split)
        .and_then(|(reader, writer, closer)| Ok((reader, writer, closer.try_clone()?, closer)));
    let Ok((reader, writer, upstream_closer, closer)) = parts else {
        stream.close_with(CloseReason::Unreachable);
        return;
    };
    let upstream = stream.clone();
    let spawned = thread::Builder::new()
        .name("sheprd-acp-mux3-up".into())
        .spawn(move || {
            let _ = crate::relay::pump(upstream, writer);
            upstream_closer.close();
        });
    if spawned.is_ok() {
        let _ = crate::relay::pump(reader, stream.clone());
    }
    stream.close();
    closer.close();
}
