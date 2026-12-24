//! One framed connection to a core. A worker thread owns the socket: it
//! writes queued frames in bounded batches, reads with a short timeout so a
//! partial frame waits for its rest, and routes what it decodes. Calls on
//! channel 0 run side by side, matched to their answers by ID.

use crate::{
    Endpoint, Error, Method, Result, Violation,
    frame::{Decoder, Frame, Kind},
    hello::{GENERATION, Hello},
    stream::{self, Attachment, End, Link, Route, Stream, Subscription},
    wire::{self, Doc, DocSet, List, Subscribed, Terminal},
};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Read, Write},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a read waits before the worker writes what is queued when no
/// descriptor wake is available (Windows pipes and non-fd test streams).
pub(crate) const POLL: Duration = Duration::from_millis(10);
/// Upper bound on an idle `poll()` wait on Unix; wakes end it immediately.
#[cfg(unix)]
const IDLE_WAIT: Duration = Duration::from_secs(5);
/// How long a write may take before the connection counts as lost.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the core has to answer the handshake.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest handshake reply accepted.
const MAX_HELLO: usize = 64 << 10;
/// How long a call waits for its answer.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Calls waiting for answers at once.
const MAX_IN_FLIGHT: usize = 64;
/// Frames queued for the worker to write.
const MAX_OUTBOUND: usize = 1024;
/// Frames written before the worker reads again.
const WRITE_BATCH: usize = 64;

struct Reply {
    result: std::result::Result<Value, Refusal>,
    route: Option<(u32, Arc<Route>)>,
}

/// A call's result, and the stream channel it opened.
struct Answer {
    result: Value,
    route: Option<(u32, Arc<Route>)>,
}

impl Refusal {
    fn into_error(self, method: Method) -> Error {
        Error::Refused {
            method,
            kind: self.data.and_then(|data| data.kind),
            message: self.message,
        }
    }
}

#[derive(serde::Deserialize)]
struct Refusal {
    #[serde(default)]
    data: Option<RefusalData>,
    #[serde(default)]
    message: String,
}

#[derive(serde::Deserialize)]
struct RefusalData {
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Default)]
struct Shared {
    lost: AtomicBool,
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    routes: Mutex<HashMap<u32, Arc<Route>>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Fails every waiting call and ends every stream.
    fn lose(&self) {
        self.lost.store(true, Ordering::Release);
        locked(&self.pending).clear();
        for (_, route) in locked(&self.routes).drain() {
            route.end(End::Lost);
        }
    }
}

/// A connection to one core. Dropping it (and every stream from it) ends
/// the connection; the core and its terminals keep running.
pub struct Core {
    hello: Hello,
    link: Link,
    next_id: AtomicU64,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

/// A framed core transport; on Unix, exposing its descriptor lets the worker
/// block in `poll()` beside a wake socket instead of waiting for `SO_RCVTIMEO`.
pub(crate) trait CoreStream: Read + Write + Send + 'static {
    #[cfg(unix)]
    fn as_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        None
    }
}

impl CoreStream for sheprd_client::Stream {
    #[cfg(unix)]
    fn as_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        Some(std::os::fd::AsFd::as_fd(self))
    }
}

impl CoreStream for sheprd_client::Bridge {
    #[cfg(unix)]
    fn as_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        Some(std::os::fd::AsFd::as_fd(self.stream()))
    }
}

impl Core {
    /// Connects to a running core. Blocking: never call it on the UI thread.
    /// A core that is not running is `Error::Connect`; this never starts one.
    pub fn connect(endpoint: &Endpoint) -> Result<Self> {
        let connect_error = |source| Error::Connect {
            path: endpoint.socket.clone(),
            source,
        };
        let stream = connect_stream(&endpoint.socket).map_err(connect_error)?;
        Self::over(stream)
    }

    /// Runs the protocol over a bridge to another machine's core, such as
    /// `sheprd_client::core_bridge::ssh`. The bridge's child lives as long as
    /// the connection. Blocking: never call it on the UI thread.
    pub fn bridged(mut bridge: sheprd_client::Bridge) -> Result<Self> {
        // A bridge writes through `ssh` or `wsl.exe`, which may stall as long
        // as a socket here may.
        bridge.stream_mut().set_write_timeout(Some(WRITE_TIMEOUT))?;
        Self::over(bridge)
    }

    /// Runs the protocol over a stream already connected to a core, such as
    /// one end of a socket pair whose other end a core in this process
    /// serves (Sheprd's demo). Blocking: never call it on the UI thread.
    pub fn over_stream(stream: sheprd_client::Stream) -> Result<Self> {
        // A Windows pipe takes its timeouts through `&mut`.
        #[cfg_attr(unix, allow(unused_mut))]
        let mut stream = stream;
        stream.set_read_timeout(Some(POLL))?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        Self::over(stream)
    }

    /// Runs the protocol over `stream`. On Unix, streams that expose a file
    /// descriptor wake immediately on outbound frames; others fall back to
    /// `POLL` read timeouts.
    pub(crate) fn over(mut stream: impl CoreStream) -> Result<Self> {
        let hello = json!({"jsonrpc": "2.0", "id": 0, "method": Method::Hello.as_str(),
            "params": {"framed": true, "generation": GENERATION}});
        let mut line = serde_json::to_vec(&hello)?;
        line.push(b'\n');
        stream.write_all(&line)?;
        stream.flush()?;
        let (reply, rest) = read_hello(&mut stream)?;
        let hello = answer(Method::Hello, &reply)?;
        let hello: Hello =
            serde_json::from_value(hello).map_err(|error| Error::Invalid(Method::Hello, error))?;
        if !hello.framed {
            return Err(Violation::Unframed.into());
        }
        hello.check()?;

        let (outbound, queue) = crossbeam_channel::bounded(MAX_OUTBOUND);
        let (wake, wait) = crate::wake::pair()?;
        let shared = Arc::new(Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let mut decoder = Decoder::default();
        decoder.push(&rest);
        let worker = Worker {
            decoder,
            queue,
            shared: Arc::clone(&shared),
            stop: Arc::clone(&stop),
            stream,
            #[cfg(unix)]
            wait,
            #[cfg(not(unix))]
            _wait: wait,
        };
        std::thread::Builder::new()
            .name("herdr-core".into())
            .spawn(move || worker.run())?;
        Ok(Self {
            hello,
            link: Link { outbound, wake },
            next_id: AtomicU64::new(1),
            shared,
            stop,
        })
    }

    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// Whether the connection dropped; every later call is `Error::Lost`.
    pub fn is_lost(&self) -> bool {
        self.shared.lost.load(Ordering::Acquire)
    }

    pub fn list(&self, all: bool) -> Result<List> {
        self.typed(Method::TerminalList, &json!({"all": all}))
    }

    /// Every terminal now, and the events after it.
    pub fn subscribe(&self) -> Result<Subscription> {
        let reply = self.call(Method::EventsSubscribe, &json!({}))?;
        let subscribed: Subscribed = parse(Method::EventsSubscribe, reply.result)?;
        let stream = self.stream(Method::EventsSubscribe, reply.route)?;
        Ok(Subscription::new(
            stream,
            subscribed.seq,
            subscribed.terminals,
        ))
    }

    pub fn attach(&self, attach: &wire::Attach<'_>) -> Result<Attachment> {
        let reply = self.call(Method::TerminalAttach, attach)?;
        let attached: wire::Attached = parse(Method::TerminalAttach, reply.result)?;
        let stream = self.stream(Method::TerminalAttach, reply.route)?;
        Ok(Attachment::new(stream, attached.terminal))
    }

    pub fn run(&self, run: &wire::Run<'_>) -> Result<Terminal> {
        self.typed(Method::TerminalRun, run)
    }

    /// Pastes text into a terminal and presses Enter, as `hc send` does.
    pub fn send(&self, send: &wire::SendText<'_>) -> Result<wire::Sent> {
        self.typed(Method::TerminalSend, send)
    }

    /// Waits until `terminal`'s program is not working, it ends, or
    /// `timeout` passes, which the core answers as a check-in. Keep
    /// `timeout` well under a call's own limit.
    pub fn wait(&self, terminal: &str, timeout: Duration) -> Result<wire::Waited> {
        self.typed(
            Method::TerminalWait,
            &json!({"terminal": terminal, "timeout": timeout.as_secs_f64()}),
        )
    }

    /// Presses `keys` in `terminal`, named as herdr-core names them
    /// (`enter`, `ctrl+c`).
    pub fn keys(&self, terminal: &str, keys: &[&str]) -> Result<()> {
        self.call(
            Method::TerminalKeys,
            &json!({"terminal": terminal, "keys": keys}),
        )
        .map(drop)
    }

    /// `terminal`'s screen as text, which the core reads itself: nothing
    /// attaches, so the terminal's size and its viewers are left alone.
    pub fn read(&self, terminal: &str) -> Result<wire::Read> {
        self.typed(Method::TerminalRead, &json!({"terminal": terminal}))
    }

    /// Runs `argv` on the core's own host, without a terminal, for at most
    /// `timeout`: what a client reaching that host only through this core
    /// can ask of it. Keep `timeout` well under a call's own limit.
    pub fn exec(&self, argv: &[&str], timeout: Duration) -> Result<wire::Executed> {
        self.typed(
            Method::MachineExec,
            &json!({"argv": argv, "timeout": timeout.as_secs_f64()}),
        )
    }

    pub fn kill(&self, terminal: &str) -> Result<Terminal> {
        self.typed(Method::TerminalKill, &json!({"terminal": terminal}))
    }

    /// Sets `terminal`'s labels; an empty value removes that label.
    pub fn label(&self, terminal: &str, labels: &BTreeMap<&str, &str>) -> Result<Terminal> {
        self.typed(
            Method::TerminalLabel,
            &json!({"terminal": terminal, "labels": labels}),
        )
    }

    pub fn doc_get(&self, name: &str) -> Result<Doc> {
        self.typed(Method::DocGet, &json!({"name": name}))
    }

    /// Writes `value` over `version` (from `doc_get`) and returns the new
    /// version; a stale version is refused. `Value::Null` deletes it.
    pub fn doc_set(&self, name: &str, value: &Value, version: u64) -> Result<u64> {
        let set: DocSet = self.typed(
            Method::DocSet,
            &json!({"name": name, "value": value, "version": version}),
        )?;
        Ok(set.version)
    }

    fn typed<R: DeserializeOwned>(&self, method: Method, params: &impl Serialize) -> Result<R> {
        parse(method, self.call(method, params)?.result)
    }

    fn stream(&self, method: Method, route: Option<(u32, Arc<Route>)>) -> Result<Stream> {
        let (channel, route) = route.ok_or(Error::Invalid(
            method,
            serde::de::Error::missing_field("channel"),
        ))?;
        Ok(Stream {
            channel,
            link: self.link.clone(),
            route,
        })
    }

    fn call(&self, method: Method, params: &impl Serialize) -> Result<Answer> {
        if self.is_lost() {
            return Err(Error::Lost);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = crossbeam_channel::bounded(1);
        {
            let mut pending = locked(&self.shared.pending);
            if pending.len() >= MAX_IN_FLIGHT {
                return Err(Error::Busy);
            }
            pending.insert(id, reply);
        }
        let message =
            json!({"jsonrpc": "2.0", "id": id, "method": method.as_str(), "params": params});
        let sent = serde_json::to_vec(&message)
            .map_err(Error::from)
            .and_then(|payload| self.link.send(0, Kind::Data, &payload));
        if let Err(error) = sent {
            locked(&self.shared.pending).remove(&id);
            return Err(error);
        }
        match answer.recv_timeout(CALL_TIMEOUT) {
            Ok(reply) => Ok(reply),
            Err(RecvTimeoutError::Timeout) => {
                locked(&self.shared.pending).remove(&id);
                Err(Error::Timeout(method))
            }
            Err(RecvTimeoutError::Disconnected) => Err(Error::Lost),
        }
        .and_then(|reply| {
            let result = reply.result.map_err(|refusal| refusal.into_error(method))?;
            Ok(Answer {
                result,
                route: reply.route,
            })
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // Streams keep the worker's queue open; they end with the core's link.
        self.stop.store(true, Ordering::Release);
        self.link.wake();
    }
}

fn parse<R: DeserializeOwned>(method: Method, value: Value) -> Result<R> {
    serde_json::from_value(value).map_err(|error| Error::Invalid(method, error))
}

/// A JSON-RPC answer's result, or the core's refusal.
fn answer(method: Method, message: &Value) -> Result<Value> {
    if let Some(error) = message.get("error") {
        let refusal: Refusal = parse(method, error.clone())?;
        return Err(refusal.into_error(method));
    }
    Ok(message.get("result").cloned().unwrap_or(Value::Null))
}

/// The plain-mode reply line, and any framed bytes read past it.
fn read_hello(stream: &mut impl Read) -> Result<(Value, Vec<u8>)> {
    let deadline = Instant::now() + HELLO_TIMEOUT;
    let mut buffer = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        if let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let rest = buffer.split_off(end + 1);
            return Ok((serde_json::from_slice(&buffer)?, rest));
        }
        if buffer.len() > MAX_HELLO {
            return Err(Violation::LongHello(MAX_HELLO).into());
        }
        if Instant::now() >= deadline {
            return Err(Error::Timeout(Method::Hello));
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(Error::Lost),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            Err(error) if waiting(&error) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn waiting(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

struct Worker<S> {
    decoder: Decoder,
    queue: Receiver<Vec<u8>>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    stream: S,
    #[cfg(unix)]
    wait: crate::wake::Wait,
    #[cfg(not(unix))]
    _wait: crate::wake::Wait,
}

impl<S: CoreStream> Worker<S> {
    fn run(mut self) {
        if let Err(error) = self.serve() {
            tracing::info!(%error, "herdr-core connection ended");
        }
        self.shared.lose();
    }

    fn serve(&mut self) -> Result<()> {
        let mut buffer = vec![0; 64 << 10];
        // Frames may have arrived right after the hello reply line.
        while let Some(frame) = self.decoder.next_frame()? {
            self.dispatch(frame)?;
        }
        while !self.stop.load(Ordering::Acquire) {
            if !self.write_queued()? {
                return Ok(());
            }
            #[cfg(unix)]
            if let Some(fd) = self.stream.as_fd() {
                if !self.queue.is_empty() {
                    continue;
                }
                if !self.wait.wait(fd, IDLE_WAIT)? {
                    continue;
                }
            }
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(Error::Lost),
                Ok(read) => self.decoder.push(&buffer[..read]),
                Err(error) if waiting(&error) => {}
                Err(error) => return Err(error.into()),
            }
            while let Some(frame) = self.decoder.next_frame()? {
                self.dispatch(frame)?;
            }
        }
        Ok(())
    }

    /// Writes a bounded batch; false once nobody can queue more.
    fn write_queued(&mut self) -> Result<bool> {
        let mut wrote = false;
        for _ in 0..WRITE_BATCH {
            match self.queue.try_recv() {
                Ok(frame) => {
                    self.stream.write_all(&frame)?;
                    wrote = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(false),
            }
        }
        if wrote {
            self.stream.flush()?;
        }
        Ok(true)
    }

    fn dispatch(&self, frame: Frame) -> Result<()> {
        match (frame.channel, frame.kind) {
            (0, Kind::Data) => self.answer(&frame.payload),
            (0, _) => Ok(()),
            (channel, Kind::Data) => {
                let route = locked(&self.shared.routes).get(&channel).cloned();
                // Bytes for a stream already detached are dropped.
                route.map_or(Ok(()), |route| {
                    route.push(&frame.payload).map_err(Error::from)
                })
            }
            (channel, Kind::Close) => {
                if let Some(route) = locked(&self.shared.routes).remove(&channel) {
                    route.end(stream::closed(&frame.payload));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn answer(&self, payload: &[u8]) -> Result<()> {
        let message: Value = serde_json::from_slice(payload)?;
        // Notifications arrive on subscription channels in framed mode.
        let Some(id) = message.get("id").and_then(Value::as_u64) else {
            return Ok(());
        };
        let Some(waiter) = locked(&self.shared.pending).remove(&id) else {
            return Ok(());
        };
        let result = match message.get("error") {
            Some(error) => Err(serde_json::from_value(error.clone()).unwrap_or(Refusal {
                data: None,
                message: error.to_string(),
            })),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        // The route exists before the caller hears back, so stream bytes
        // that follow the answer are never dropped.
        let route = result
            .as_ref()
            .ok()
            .and_then(|result| result.get("channel")?.as_u64())
            .and_then(|channel| u32::try_from(channel).ok())
            .map(|channel| {
                let route = Arc::new(Route::new());
                locked(&self.shared.routes).insert(channel, Arc::clone(&route));
                (channel, route)
            });
        if let Err(unheard) = waiter.try_send(Reply { result, route }) {
            // The caller gave up; its stream has no reader.
            if let Some((channel, _)) = unheard.into_inner().route {
                locked(&self.shared.routes).remove(&channel);
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
fn connect_stream(path: &std::path::Path) -> io::Result<sheprd_client::Stream> {
    let stream = sheprd_client::Stream::connect(path)?;
    stream.set_read_timeout(Some(POLL))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    Ok(stream)
}

/// The core's pipe name is open to every local account, so the pipe must be
/// one this user owns before anything is sent.
#[cfg(windows)]
fn connect_stream(path: &std::path::Path) -> io::Result<sheprd_client::Stream> {
    let mut stream = sheprd_client::Stream::connect_owned(path)?;
    stream.set_read_timeout(Some(POLL))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    Ok(stream)
}
