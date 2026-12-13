//! Cross-platform `DisplayStreamHub` managing persistent `SHFM`/`SHCF` binary
//! push streams from `sheprd-acp display stream` over local stdio,
//! `SshLane::Stream`, Cloud, and WSL.
//!
//! Enforces:
//! - At most 1 active stream per `(route_key, target_spec)` shared across all
//!   desktop chat panes and paired mobile viewers.
//! - Per-SSH-host concurrent stream cap (2 direct SSH / 1 relay SSH) so
//!   `SshLane::Quick` and `Bulk` commands are never starved.
//! - Immediate teardown on last viewer unsubscribe or 3s lease expiry (0% CPU).
//! - Untrusted-frame rate limiting (headers + heartbeats) and JPEG SOF bomb checks.

use super::discovery::{build_remote_command, locate_local_acp, route_key};
use crate::{
    chat::Route,
    machine::{
        picture,
        stream::{StreamFrame, StreamSnapshot, StreamStatus},
    },
};
use gpui::{App, AsyncApp, Global};
use sheprd_chat_protocol::screen::{
    DisplayTargetSpec, FLAG_HEARTBEAT, FrameHeader, HEADER_LEN, RateVerdict, StreamRateLimiter,
    StreamSpec, decode_header, encode_config, read_handshake, validate_jpeg_dimensions,
};
use std::{
    collections::HashMap,
    io::{ErrorKind, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Maximum concurrent display streams on one direct SSH host.
pub(crate) const MAX_DIRECT_SSH_STREAMS: usize = 2;
/// Maximum concurrent display streams on one relay SSH host (protects relay session cap).
pub(crate) const MAX_RELAY_SSH_STREAMS: usize = 1;
/// Hard startup deadline waiting for the host's initial handshake before tearing down.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(12);

/// Unique key for one active remote or local display stream.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct StreamKey {
    pub(crate) route_key: String,
    pub(crate) target: String,
}

impl StreamKey {
    pub(crate) fn new(route: &Route, target: &str) -> Self {
        Self {
            route_key: route_key(route),
            target: target.to_owned(),
        }
    }
}

struct ViewerLease {
    spec: StreamSpec,
    expires_at: Instant,
}

struct SharedStream {
    feed: crate::display::recording::Feed,
    latest: Mutex<Option<Arc<StreamFrame>>>,
    status: Mutex<StreamStatus>,
    backend: Mutex<Option<String>>,
    desired: Mutex<StreamSpec>,
    stop: AtomicBool,
    handshake_done: AtomicBool,
    origin: Instant,
    lease_until_ms: AtomicU64,
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    _ssh_channel: Mutex<Option<sheprd_client::SshChannel>>,
}

impl SharedStream {
    fn new(spec: StreamSpec, lease_until: Instant) -> Self {
        let origin = Instant::now();
        let ms = lease_until
            .saturating_duration_since(origin)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        Self {
            feed: Default::default(),
            latest: Mutex::new(None),
            status: Mutex::new(StreamStatus::Connecting),
            backend: Mutex::new(None),
            desired: Mutex::new(spec),
            stop: AtomicBool::new(false),
            handshake_done: AtomicBool::new(false),
            origin,
            lease_until_ms: AtomicU64::new(ms),
            stdin: Mutex::new(None),
            child: Mutex::new(None),
            _ssh_channel: Mutex::new(None),
        }
    }

    fn extend_lease(&self, until: Instant) {
        let ms: u64 = until
            .saturating_duration_since(self.origin)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        self.lease_until_ms.store(ms, Ordering::Release);
    }

    fn is_expired(&self) -> bool {
        let elapsed: u64 = self
            .origin
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        elapsed > self.lease_until_ms.load(Ordering::Acquire)
    }

    fn shutdown(&self) {
        self.feed.end();
        self.stop.store(true, Ordering::Release);
        // Dropping stdin first signals `sheprd-acp display stream` to stop its
        // capture children cleanly via its own `ChildGuard` on stdin EOF.
        let _ = self
            .stdin
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let child = self
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let ssh_channel = self
            ._ssh_channel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(child) = child {
            reap_stream_child_async(child, ssh_channel);
        }
    }

    fn update_spec(&self, spec: StreamSpec) {
        let mut desired = self.desired.lock().unwrap_or_else(PoisonError::into_inner);
        if *desired == spec {
            return;
        }
        *desired = spec;
        drop(desired);
        let packet = encode_config(spec);
        let mut guard = self.stdin.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stdin) = guard.as_mut() {
            let _ = stdin.write_all(&packet);
            let _ = stdin.flush();
        }
    }

    fn snapshot(&self) -> (StreamSnapshot, Option<String>) {
        let status = self
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let frame = self
            .latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let backend = self
            .backend
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (StreamSnapshot { status, frame }, backend)
    }
}

struct ActiveStream {
    route_key: String,
    viewers: HashMap<String, ViewerLease>,
    shared: Arc<SharedStream>,
    retry_after: Option<Instant>,
}

/// App-wide hub managing persistent binary push streams for remote hosts and
/// local/remote Android devices.
#[derive(Default)]
pub(crate) struct DisplayStreamHub {
    streams: HashMap<StreamKey, ActiveStream>,
}

impl Global for DisplayStreamHub {}

/// Maximum concurrent display streams permitted for `route`.
pub(crate) fn stream_cap_for_route(route: &Route) -> usize {
    match route {
        Route::Ssh(host) if sheprd_client::relay_host::is_relay_target(host) => {
            MAX_RELAY_SSH_STREAMS
        }
        Route::Ssh(_) => MAX_DIRECT_SSH_STREAMS,
        Route::Local | Route::Remote(_) => 4,
    }
}

/// Registers or refreshes a viewer lease on `(route, target)` and returns the
/// current stream snapshot plus the active capture backend label (e.g. `scrcpy`).
pub(crate) fn subscribe(
    viewer_id: &str,
    route: &Route,
    target: &str,
    spec: StreamSpec,
    ttl: Duration,
    cx: &mut App,
) -> (StreamSnapshot, Option<String>) {
    let Ok(parsed_target) = DisplayTargetSpec::parse(target) else {
        return (
            StreamSnapshot {
                status: StreamStatus::Failed("Invalid display target".into()),
                frame: None,
            },
            None,
        );
    };
    let spec = StreamSpec::new(spec.width, spec.quality, spec.max_fps);
    let key = StreamKey::new(route, &parsed_target.as_arg());
    let now = Instant::now();
    let expires_at = now + ttl;

    let hub = cx.default_global::<DisplayStreamHub>();
    // Prune dead leases across all streams first so freed SSH slots are immediately reusable.
    let mut dead_keys = Vec::new();
    for (k, entry) in &mut hub.streams {
        entry.viewers.retain(|_, l| l.expires_at > now);
        if entry.viewers.is_empty() && k != &key {
            entry.shared.shutdown();
            dead_keys.push(k.clone());
        }
    }
    for k in dead_keys {
        hub.streams.remove(&k);
    }

    let mut need_spawn: Option<(Arc<SharedStream>, StreamSpec)> = None;
    let result = if let Some(entry) = hub.streams.get_mut(&key) {
        entry.viewers.retain(|_, l| l.expires_at > now);
        entry
            .viewers
            .insert(viewer_id.to_owned(), ViewerLease { spec, expires_at });
        let max_expiry = entry
            .viewers
            .values()
            .map(|l| l.expires_at)
            .max()
            .unwrap_or(expires_at);
        let desired = StreamSpec::merge(entry.viewers.values().map(|l| l.spec)).unwrap_or(spec);
        let (snap, backend) = entry.shared.snapshot();
        match snap.status {
            StreamStatus::Stopped | StreamStatus::Failed(_) => {
                let can_retry = entry.retry_after.is_none_or(|at| now >= at);
                if can_retry {
                    let shared = Arc::new(SharedStream::new(desired, max_expiry));
                    if let Some(prev) = snap.frame.clone() {
                        *shared.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(prev);
                    }
                    entry.shared.shutdown();
                    entry.shared = shared.clone();
                    entry.retry_after = Some(now + Duration::from_secs(3));
                    need_spawn = Some((shared, desired));
                    entry.shared.snapshot()
                } else {
                    (snap, backend)
                }
            }
            StreamStatus::Connecting | StreamStatus::Streaming => {
                entry.shared.extend_lease(max_expiry);
                entry.shared.update_spec(desired);
                (snap, backend)
            }
            StreamStatus::Unsupported => (snap, backend),
        }
    } else {
        // Enforce per-host SSH channel cap to protect Quick/Bulk and relay limits.
        let cap = stream_cap_for_route(route);
        let active_for_host = hub
            .streams
            .values()
            .filter(|e| e.route_key == key.route_key)
            .count();
        if active_for_host >= cap {
            // Evict the oldest stream on this host if all its viewers are older, else fail cleanly.
            return (
                StreamSnapshot {
                    status: StreamStatus::Failed(
                        "Display stream limit reached for this host — pause another viewer first"
                            .into(),
                    ),
                    frame: None,
                },
                None,
            );
        }
        let shared = Arc::new(SharedStream::new(spec, expires_at));
        let mut viewers = HashMap::new();
        viewers.insert(viewer_id.to_owned(), ViewerLease { spec, expires_at });
        let snap = shared.snapshot();
        hub.streams.insert(
            key.clone(),
            ActiveStream {
                route_key: key.route_key.clone(),
                viewers,
                shared: shared.clone(),
                retry_after: Some(now + Duration::from_secs(3)),
            },
        );
        need_spawn = Some((shared, spec));
        snap
    };

    if let Some((shared, initial_spec)) = need_spawn {
        spawn_stream(route.clone(), parsed_target, initial_spec, shared, cx);
    }
    result
}

/// Releases a viewer's lease, immediately shutting down the remote stream if no viewers remain.
pub(crate) fn unsubscribe(viewer_id: &str, route: &Route, target: &str, cx: &mut App) {
    if !cx.has_global::<DisplayStreamHub>() {
        return;
    }
    let key = StreamKey::new(route, target);
    let hub = cx.global_mut::<DisplayStreamHub>();
    let now = Instant::now();
    let should_remove = if let Some(entry) = hub.streams.get_mut(&key) {
        entry.viewers.remove(viewer_id);
        entry.viewers.retain(|_, l| l.expires_at > now);
        if entry.viewers.is_empty() {
            entry.shared.shutdown();
            true
        } else {
            if let Some(max_expiry) = entry.viewers.values().map(|l| l.expires_at).max() {
                entry.shared.extend_lease(max_expiry);
            }
            if let Some(desired) = StreamSpec::merge(entry.viewers.values().map(|l| l.spec)) {
                entry.shared.update_spec(desired);
            }
            false
        }
    } else {
        false
    };
    if should_remove {
        hub.streams.remove(&key);
    }
}

/// Touches an ephemeral phone viewer lease and returns an active push-stream
/// frame if available (zero extra remote capture).
pub(crate) fn touch_remote_frame(
    route: &Route,
    target: &str,
    width: u32,
    quality: u8,
    cx: &mut App,
) -> Option<Arc<StreamFrame>> {
    let (snap, _) = subscribe(
        "remote-http",
        route,
        target,
        StreamSpec::new(width, quality, 6),
        Duration::from_secs(10),
        cx,
    );
    if snap.status == StreamStatus::Streaming {
        snap.frame
    } else {
        None
    }
}

fn spawn_stream(
    route: Route,
    target: DisplayTargetSpec,
    initial_spec: StreamSpec,
    shared: Arc<SharedStream>,
    cx: &mut App,
) {
    let background = cx.background_executor().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let (wake_tx, mut wake_rx) = mpsc::sync_channel::<()>(1);
        let thread_name = format!("sheprd-disp-{}", target.as_arg());
        let spawned = thread::Builder::new()
            .name(thread_name)
            .spawn(move || run_process_stream(route, target, initial_spec, shared, wake_tx));
        if spawned.is_err() {
            return;
        }
        while let Some(rx) = background
            .spawn(async move { wake_rx.recv().ok().map(|()| wake_rx) })
            .await
        {
            wake_rx = rx;
            cx.update(|cx| cx.refresh_windows());
        }
    })
    .detach();
}

fn build_stream_command(
    route: &Route,
    target: &DisplayTargetSpec,
    spec: StreamSpec,
    stop: &AtomicBool,
) -> Result<(Command, Option<sheprd_client::SshChannel>), String> {
    let target_arg = target.as_arg();
    match route {
        Route::Local => {
            let Some(program) = locate_local_acp() else {
                return Err("sheprd-acp was not found locally".into());
            };
            let mut cmd = sheprd_client::new_command(&program);
            cmd.args([
                "display",
                "stream",
                "--target",
                &target_arg,
                "--width",
                &spec.width.to_string(),
                "--quality",
                &spec.quality.to_string(),
                "--fps",
                &spec.max_fps.to_string(),
            ]);
            Ok((cmd, None))
        }
        Route::Ssh(host) => {
            let args = format!(
                "display stream --target {} --width {} --quality {} --fps {}",
                sheprd_client::shell_quote(&target_arg),
                spec.width,
                spec.quality,
                spec.max_fps
            );
            let script = crate::chat::remote_program_script(&args);
            sheprd_client::shared_script_command_until(
                host,
                &script,
                sheprd_client::SshLane::Stream,
                Instant::now() + Duration::from_secs(20),
                || stop.load(Ordering::Acquire),
            )
            .map_err(|e| e.to_string())
        }
        Route::Remote(connect) => {
            let args = format!(
                "display stream --target {} --width {} --quality {} --fps {}",
                sheprd_client::shell_quote(&target_arg),
                spec.width,
                spec.quality,
                spec.max_fps
            );
            let script = crate::chat::remote_program_script(&args);
            let cmd = build_remote_command(connect, &script, stop).map_err(|e| e.to_string())?;
            Ok((cmd, None))
        }
    }
}

fn run_process_stream(
    route: Route,
    target: DisplayTargetSpec,
    initial_spec: StreamSpec,
    shared: Arc<SharedStream>,
    wake: mpsc::SyncSender<()>,
) {
    let (mut cmd, ssh_channel) =
        match build_stream_command(&route, &target, initial_spec, &shared.stop) {
            Ok(pair) => pair,
            Err(msg) => {
                set_status(&shared, StreamStatus::Failed(msg), &wake);
                return;
            }
        };
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    *shared
        ._ssh_channel
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = ssh_channel;

    crate::owned_process::isolate(&mut cmd);
    let mut child = match cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            set_status(&shared, StreamStatus::Failed(err.to_string()), &wake);
            return;
        }
    };
    let Some(stdout) = child.stdout.take() else {
        reap_stream_child(child, None);
        set_status(
            &shared,
            StreamStatus::Failed("missing display stream stdout".into()),
            &wake,
        );
        return;
    };
    let stdin = child.stdin.take();
    *shared.stdin.lock().unwrap_or_else(PoisonError::into_inner) = stdin;
    *shared.child.lock().unwrap_or_else(PoisonError::into_inner) = Some(child);

    // Watchdog thread enforces both the startup handshake deadline (independent
    // of viewer lease renewals) and idle lease expiry.
    let watchdog_shared = shared.clone();
    let watchdog_wake = wake.clone();
    let _ = thread::Builder::new()
        .name("sheprd-disp-lease".into())
        .spawn(move || {
            while !watchdog_shared.stop.load(Ordering::Acquire) {
                if !watchdog_shared.handshake_done.load(Ordering::Acquire)
                    && watchdog_shared.origin.elapsed() >= HANDSHAKE_TIMEOUT
                {
                    set_status(
                        &watchdog_shared,
                        StreamStatus::Failed("display stream timed out waiting for host".into()),
                        &watchdog_wake,
                    );
                    watchdog_shared.shutdown();
                    return;
                }
                if watchdog_shared.is_expired() {
                    watchdog_shared.shutdown();
                    return;
                }
                thread::sleep(Duration::from_millis(500));
            }
        });

    consume_stream(stdout, initial_spec, &shared, &wake);
    shared.shutdown();
}

/// Gives a stream child a short grace period to exit cleanly on stdin EOF
/// (so `sheprd-acp` can reap its capture tools via `ChildGuard`), then terminates
/// and kills the entire owned process tree before reaping the child.
fn reap_stream_child(mut child: Child, _ssh_channel: Option<sheprd_client::SshChannel>) {
    let eof_deadline = Instant::now() + Duration::from_millis(450);
    while Instant::now() < eof_deadline {
        if crate::owned_process::exited(&mut child).unwrap_or(true) {
            let _ = child.wait();
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    crate::owned_process::terminate(&child);
    let term_deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < term_deadline {
        if crate::owned_process::exited(&mut child).unwrap_or(true) {
            let _ = child.wait();
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
    crate::owned_process::kill(&mut child);
    let _ = child.wait();
}

fn reap_stream_child_async(child: Child, ssh_channel: Option<sheprd_client::SshChannel>) {
    let slot = Arc::new(Mutex::new(Some((child, ssh_channel))));
    let worker_slot = slot.clone();
    if thread::Builder::new()
        .name("sheprd-disp-reap".into())
        .spawn(move || {
            if let Some((child, ssh_channel)) = worker_slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                reap_stream_child(child, ssh_channel);
            }
        })
        .is_err()
        && let Some((child, ssh_channel)) =
            slot.lock().unwrap_or_else(PoisonError::into_inner).take()
    {
        reap_stream_child(child, ssh_channel);
    }
}

enum StreamPacket {
    Heartbeat(FrameHeader),
    Frame(FrameHeader, Vec<u8>),
    Eof,
    Error(String),
}

/// Reads handshake + `SHFM` frames from `reader` with rate limiting, timed
/// deferred-frame publication, and JPEG decompression-bomb validation.
fn consume_stream<R: Read + Send + 'static>(
    mut reader: R,
    initial_spec: StreamSpec,
    shared: &Arc<SharedStream>,
    wake: &mpsc::SyncSender<()>,
) {
    let hs = match read_handshake(&mut reader) {
        Ok(hs) => hs,
        Err(err) => {
            if !shared.stop.load(Ordering::Acquire) {
                let status = if err.kind() == ErrorKind::UnexpectedEof {
                    StreamStatus::Unsupported
                } else {
                    StreamStatus::Failed(err.to_string())
                };
                set_status(shared, status, wake);
            }
            return;
        }
    };
    if !hs.ok || !hs.stream {
        shared.handshake_done.store(true, Ordering::Release);
        let msg = hs
            .message
            .unwrap_or_else(|| "display stream was refused by the host".into());
        set_status(shared, StreamStatus::Failed(msg), wake);
        return;
    }
    shared.handshake_done.store(true, Ordering::Release);
    *shared
        .backend
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = hs.backend;

    // Push any viewer spec changes that arrived while connecting.
    let current_desired = *shared
        .desired
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if current_desired != initial_spec {
        let packet = encode_config(current_desired);
        if let Some(stdin) = shared
            .stdin
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            let _ = stdin.write_all(&packet);
            let _ = stdin.flush();
        }
    }

    set_status(shared, StreamStatus::Streaming, wake);

    // Read framed headers/payloads on a dedicated thread so the main loop can
    // wake on `recv_timeout` to publish deferred frames right as their rate
    // window opens rather than waiting for the 5-second heartbeat.
    let (pkt_tx, pkt_rx) = mpsc::sync_channel::<StreamPacket>(2);
    let reader_stop = shared.clone();
    let _ = thread::Builder::new()
        .name("sheprd-disp-read".into())
        .spawn(move || {
            loop {
                if reader_stop.stop.load(Ordering::Acquire) {
                    return;
                }
                let mut header_buf = [0u8; HEADER_LEN];
                if let Err(err) = reader.read_exact(&mut header_buf) {
                    let pkt = if err.kind() == ErrorKind::UnexpectedEof {
                        StreamPacket::Eof
                    } else {
                        StreamPacket::Error(err.to_string())
                    };
                    let _ = pkt_tx.send(pkt);
                    return;
                }
                let header = match decode_header(&header_buf) {
                    Ok(h) => h,
                    Err(err) => {
                        let _ = pkt_tx.send(StreamPacket::Error(err.to_string()));
                        return;
                    }
                };
                if header.flags & FLAG_HEARTBEAT != 0 {
                    if pkt_tx.send(StreamPacket::Heartbeat(header)).is_err() {
                        return;
                    }
                    continue;
                }
                let mut jpeg = vec![0u8; header.jpeg_len];
                if let Err(err) = reader.read_exact(&mut jpeg) {
                    let _ = pkt_tx.send(StreamPacket::Error(err.to_string()));
                    return;
                }
                if pkt_tx.send(StreamPacket::Frame(header, jpeg)).is_err() {
                    return;
                }
            }
        });

    let mut seq = shared
        .latest
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |f| f.seq);
    let stream_origin = Instant::now();
    let mut limiter = StreamRateLimiter::new(Duration::ZERO, current_desired.max_fps);
    let mut deferred: Option<(FrameHeader, Vec<u8>, u8)> = None;

    loop {
        if shared.stop.load(Ordering::Acquire) || shared.is_expired() {
            break;
        }
        let spec = *shared
            .desired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let wait = if deferred.is_some() {
            let remaining = limiter.time_until_ready(stream_origin.elapsed(), spec.max_fps);
            if remaining.is_zero() {
                if let Some((hdr, bytes, quality)) = deferred.take() {
                    if !publish_frame(shared, wake, &mut seq, hdr, bytes, quality) {
                        return;
                    }
                    limiter.mark_published(stream_origin.elapsed());
                }
                Duration::from_millis(500)
            } else {
                remaining.clamp(Duration::from_millis(5), Duration::from_millis(500))
            }
        } else {
            Duration::from_millis(500)
        };

        let pkt = match pkt_rx.recv_timeout(wait) {
            Ok(pkt) => pkt,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => StreamPacket::Eof,
        };

        let spec = *shared
            .desired
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let elapsed = stream_origin.elapsed();

        match pkt {
            StreamPacket::Eof => {
                if let Some((hdr, bytes, quality)) = deferred.take() {
                    let _ = publish_frame(shared, wake, &mut seq, hdr, bytes, quality);
                }
                break;
            }
            StreamPacket::Error(msg) => {
                if let Some((hdr, bytes, quality)) = deferred.take() {
                    let _ = publish_frame(shared, wake, &mut seq, hdr, bytes, quality);
                }
                if !shared.stop.load(Ordering::Acquire) {
                    set_status(shared, StreamStatus::Failed(msg), wake);
                    return;
                }
                break;
            }
            StreamPacket::Heartbeat(_header) => {
                if !limiter.record_budget(elapsed, HEADER_LEN, spec.max_fps) {
                    set_status(
                        shared,
                        StreamStatus::Failed("stream frame rate exceeded safe budget".into()),
                        wake,
                    );
                    return;
                }
                if deferred.is_some()
                    && limiter.time_until_ready(elapsed, spec.max_fps).is_zero()
                    && let Some((hdr, bytes, quality)) = deferred.take()
                {
                    if !publish_frame(shared, wake, &mut seq, hdr, bytes, quality) {
                        return;
                    }
                    limiter.mark_published(elapsed);
                }
            }
            StreamPacket::Frame(header, jpeg) => {
                let verdict = limiter.check(
                    elapsed,
                    HEADER_LEN.saturating_add(header.jpeg_len),
                    spec.max_fps,
                );
                if verdict == RateVerdict::Flood {
                    set_status(
                        shared,
                        StreamStatus::Failed("stream frame rate exceeded safe budget".into()),
                        wake,
                    );
                    return;
                }
                if jpeg.len() < 4 || jpeg[0] != 0xff || jpeg[1] != 0xd8 {
                    continue;
                }
                match verdict {
                    RateVerdict::Accept => {
                        deferred = None;
                        if !publish_frame(shared, wake, &mut seq, header, jpeg, spec.quality) {
                            return;
                        }
                    }
                    RateVerdict::Defer => {
                        deferred = Some((header, jpeg, spec.quality));
                    }
                    RateVerdict::Flood => return,
                }
            }
        }
    }

    set_status(shared, StreamStatus::Stopped, wake);
}

fn publish_frame(
    shared: &Arc<SharedStream>,
    wake: &mpsc::SyncSender<()>,
    seq: &mut u64,
    header: FrameHeader,
    jpeg: Vec<u8>,
    encoded_quality: u8,
) -> bool {
    let Some((encoded_width, _)) =
        validate_jpeg_dimensions(&jpeg, (header.screen_w, header.screen_h))
    else {
        set_status(
            shared,
            StreamStatus::Failed("stream frame dimensions exceed safe bounds".into()),
            wake,
        );
        return false;
    };
    // A frame that passed the size checks but does not decode is skipped.
    let Ok(texture) = picture::decode(&jpeg, image::ImageFormat::Jpeg) else {
        return true;
    };
    *seq = seq.wrapping_add(1);
    let frame = Arc::new(StreamFrame {
        feed: shared.feed.clone(),
        hash: format!("{:016x}", header.hash),
        width: header.screen_w,
        height: header.screen_h,
        encoded_width,
        encoded_quality,
        jpeg: Arc::<[u8]>::from(jpeg),
        texture,
        seq: *seq,
        received_at: Instant::now(),
    });
    shared
        .feed
        .jpeg(frame.jpeg.clone(), (frame.width, frame.height));
    *shared.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame);
    let _ = wake.try_send(());
    true
}

fn set_status(shared: &Arc<SharedStream>, status: StreamStatus, wake: &mpsc::SyncSender<()>) {
    if !matches!(status, StreamStatus::Connecting | StreamStatus::Streaming) {
        shared.feed.end();
    }
    *shared.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    let _ = wake.try_send(());
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests;
