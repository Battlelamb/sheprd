//! One bounded replication job per connected machine, across all app windows.
//! Host commands retain the existing SSH/relay/cloud/WSL authentication policy.
use super::service::{self, Mailbox, Snapshot, Status};
use crate::{SheprdWindow, teleport::Host, window::main_window::MainWindow};
use sheprd_client::ScriptLimits;
use sheprd_traces::{StoreReadPool, StoreWriterHandle, sync};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const CONCURRENT: usize = 4;
const INTERVAL: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(60);
const CATCH_UP: Duration = Duration::from_secs(1);
const ROUNDS: usize = 4;

pub(super) type Phase =
    sheprd_control_protocol::protocol::app::TraceSyncState<Arc<sheprd_traces::Error>>;
pub(super) type Report =
    sheprd_control_protocol::protocol::app::TracePeer<Arc<sheprd_traces::Error>>;

pub(crate) struct Wanted {
    pub(crate) label: String,
    pub(crate) host: Host,
    target: sheprd_client::ConnectTarget,
}

pub(crate) fn wanted(cx: &gpui::App) -> BTreeMap<String, Wanted> {
    wanted_for(cx, |_| true)
}

pub(crate) fn wanted_for(
    cx: &gpui::App,
    include: impl Fn(&SheprdWindow) -> bool,
) -> BTreeMap<String, Wanted> {
    let mut wanted = BTreeMap::new();
    for window in MainWindow::all(cx) {
        if let Ok(view) = window.read(cx)
            && include(view)
        {
            for (key, host) in hosts(view) {
                wanted.entry(key).or_insert(host);
            }
        }
    }
    wanted
}

fn hosts(view: &SheprdWindow) -> BTreeMap<String, Wanted> {
    view.endpoints
        .iter()
        .enumerate()
        .filter_map(|(index, endpoint)| {
            let live = if index == view.selected_endpoint {
                &view.live
            } else {
                &endpoint.live
            };
            let core = crate::core_terminals::Host::Remote(crate::browser::scope(endpoint));
            if !endpoint.enabled
                || !(live.status.is_connected() || view.core_terminals.is_connected(&core))
            {
                return None;
            }
            let host = Host::new(&endpoint.connection.target).ok()?;
            if host.is_local() {
                return None;
            }
            Some((
                host.machine_identity(),
                Wanted {
                    label: endpoint.label.clone(),
                    host,
                    target: endpoint.connection.target.clone(),
                },
            ))
        })
        .collect()
}

struct Job {
    cancelled: Arc<AtomicBool>,
    result: mpsc::Receiver<sheprd_traces::Result<Outcome>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

struct Outcome {
    more: bool,
    snapshot: Snapshot,
}

struct Peer {
    wanted: Wanted,
    next: Instant,
    phase: Phase,
    job: Option<Job>,
}

#[derive(Default)]
pub(super) struct Replication {
    peers: BTreeMap<String, Peer>,
}

impl Replication {
    pub(super) fn reports(&self) -> Vec<Report> {
        self.peers
            .values()
            .map(|peer| Report {
                host: peer.wanted.label.clone(),
                state: peer.phase.clone(),
            })
            .collect()
    }

    pub(super) fn poll(
        &mut self,
        wanted: BTreeMap<String, Wanted>,
        mailbox: &Mailbox,
        writer: Option<&StoreWriterHandle>,
        readers: Option<&StoreReadPool>,
    ) {
        let now = Instant::now();
        let previous = self.peers.len();
        self.peers.retain(|key, _| wanted.contains_key(key)); // Drop cancels detached hosts.
        if previous != self.peers.len() {
            mailbox.changed();
        }
        for (key, wanted) in wanted {
            if let Some(peer) = self.peers.get_mut(&key) {
                peer.wanted = wanted;
            } else {
                self.peers.insert(
                    key,
                    Peer {
                        wanted,
                        next: now,
                        phase: Phase::Waiting,
                        job: None,
                    },
                );
                mailbox.changed();
            }
        }
        for (key, peer) in &mut self.peers {
            let Some(job) = &peer.job else { continue };
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Err(sync::Error::WorkerStopped.into()),
            };
            peer.job = None;
            match result {
                Ok(outcome) => {
                    peer.next = now
                        + if outcome.more {
                            CATCH_UP
                        } else {
                            crate::stagger::period(key, INTERVAL)
                        };
                    peer.phase = if outcome.more {
                        Phase::Syncing
                    } else {
                        Phase::Ready
                    };
                    mailbox.put(Status::Ready(Arc::new(outcome.snapshot)));
                }
                Err(error) => {
                    peer.next = now + RETRY;
                    peer.phase = Phase::Failed {
                        error: Arc::new(error),
                    };
                    mailbox.changed();
                }
            }
        }
        let (Some(writer), Some(readers)) = (writer, readers) else {
            return;
        };
        let running = self
            .peers
            .values()
            .filter(|peer| peer.job.is_some())
            .count();
        let mut due: Vec<_> = self
            .peers
            .iter_mut()
            .filter(|(_, peer)| peer.job.is_none() && now >= peer.next)
            .collect();
        due.sort_by_key(|(_, peer)| peer.next);
        for (key, peer) in due.into_iter().take(CONCURRENT.saturating_sub(running)) {
            let cancelled = Arc::new(AtomicBool::new(false));
            let flag = cancelled.clone();
            let (sender, result) = mpsc::sync_channel(1);
            let host = peer.wanted.host.clone();
            let target = peer.wanted.target.clone();
            let route = key.clone();
            let writer = writer.clone();
            let readers = readers.clone();
            match std::thread::Builder::new()
                .name("traces-replication".into())
                .spawn(move || {
                    let _ = sender.send(run(&host, &target, &route, &flag, &writer, &readers));
                }) {
                Ok(_) => {
                    peer.job = Some(Job { cancelled, result });
                    peer.phase = Phase::Syncing;
                }
                Err(error) => {
                    peer.phase = Phase::Failed {
                        error: Arc::new(sync::Error::Io(error).into()),
                    };
                    peer.next = now + RETRY;
                }
            }
            mailbox.changed();
        }
    }
}

const ROUND_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_POLL: Duration = Duration::from_millis(50);

enum StreamAttempt {
    Done(bool),
    Fallback,
}

fn run(
    host: &Host,
    target: &sheprd_client::ConnectTarget,
    route: &str,
    cancelled: &AtomicBool,
    writer: &StoreWriterHandle,
    readers: &StoreReadPool,
) -> sheprd_traces::Result<Outcome> {
    let mut more = true;
    let streamed = match target {
        sheprd_client::ConnectTarget::Ssh { target: ssh, .. } => {
            match run_ssh_stream(ssh, route, cancelled, writer, readers)? {
                StreamAttempt::Done(remaining) => {
                    more = remaining;
                    true
                }
                StreamAttempt::Fallback => false,
            }
        }
        _ => false,
    };
    if !streamed {
        let script = crate::chat::remote_program_script("traces exchange"); // i18n: data
        for _ in 0..ROUNDS {
            if cancelled.load(Ordering::Acquire) {
                break;
            }
            let request = readers
                .with_read_only(|store| store.sync_request(route))?
                .ok_or(sheprd_traces::Error::NoStateDirectory)?;
            let input = sync::encode(&request)?;
            let mut output = Vec::new();
            host.stream(
                &script,
                input.as_slice(),
                &mut output,
                ScriptLimits {
                    output: sync::MAX_BYTES as u64,
                    idle: ROUND_TIMEOUT,
                },
                cancelled,
            )
            .map_err(|error| sheprd_traces::Error::Sync(error.into()))?;
            if cancelled.load(Ordering::Acquire) {
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::Interrupted)).into(),
                );
            }
            let reply: sync::Response = sync::decode(&output)?;
            let route_owned = route.to_owned();
            let now = chrono::Utc::now().timestamp_millis();
            more = writer
                .write_low(move |store| store.sync_complete(&route_owned, &request, reply, now))?;
            if !more {
                break;
            }
        }
    }
    let snapshot = readers
        .with_read_only(service::snapshot)?
        .ok_or(sheprd_traces::Error::NoStateDirectory)?;
    Ok(Outcome { more, snapshot })
}

/// Kills and reaps a streaming trace SSH child on every exit path (including
/// early `?` returns, timeouts, and cancellation) before its shared SSH
/// channel guard is dropped.
struct StreamChild {
    child: std::process::Child,
    write_tx: Option<mpsc::SyncSender<Vec<u8>>>,
    graceful: bool,
}

impl Drop for StreamChild {
    fn drop(&mut self) {
        // Closing the request sender lets the writer thread drop stdin (EOF).
        drop(self.write_tx.take());
        if self.graceful {
            let reap_deadline = Instant::now() + Duration::from_secs(2);
            while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < reap_deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Polls `rx` until a value arrives, `deadline` expires, or `cancelled` fires.
fn recv_until<T>(
    rx: &mpsc::Receiver<T>,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<T, StreamWaitError> {
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(StreamWaitError::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(StreamWaitError::TimedOut);
        }
        match rx.recv_timeout(left.min(STREAM_POLL)) {
            Ok(value) => return Ok(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(StreamWaitError::Disconnected),
        }
    }
}

enum StreamWaitError {
    Cancelled,
    TimedOut,
    Disconnected,
}

/// Runs up to [`ROUNDS`] trace exchanges over a single shared-master SSH
/// channel (`sheprd-acp traces exchange --stream`), indexing the remote host
/// only once. Falls back cleanly if the remote binary predates `--stream`.
fn run_ssh_stream(
    ssh_target: &str,
    route: &str,
    cancelled: &AtomicBool,
    writer: &StoreWriterHandle,
    readers: &StoreReadPool,
) -> sheprd_traces::Result<StreamAttempt> {
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        process::Stdio,
    };
    let script = crate::chat::remote_program_script("traces exchange --stream"); // i18n: data
    let (mut command, _channel) = sheprd_client::shared_script_command_until(
        ssh_target,
        &script,
        sheprd_client::SshLane::Quick,
        Instant::now() + ROUND_TIMEOUT,
        || cancelled.load(Ordering::Acquire),
    )
    .map_err(|error| sheprd_traces::Error::Sync(error.into()))?;
    if cancelled.load(Ordering::Acquire) {
        return Err(sync::Error::Io(std::io::Error::from(std::io::ErrorKind::Interrupted)).into());
    }
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(sync::Error::Io)?;
    // Declared after `_channel` so `StreamChild::drop` always reaps the child
    // before the shared SSH master channel slot is released.
    let mut guard = StreamChild {
        child,
        write_tx: None,
        graceful: false,
    };
    let (Some(mut stdin), Some(stdout)) = (guard.child.stdin.take(), guard.child.stdout.take())
    else {
        return Ok(StreamAttempt::Fallback);
    };
    let (write_tx, write_rx) = mpsc::sync_channel::<Vec<u8>>(1);
    let (write_done_tx, write_done_rx) = mpsc::sync_channel::<std::io::Result<()>>(1);
    std::thread::Builder::new()
        .name("traces-stream-write".into())
        .spawn(move || {
            for payload in write_rx {
                let res = stdin.write_all(&payload).and_then(|()| stdin.flush());
                let failed = res.is_err();
                if write_done_tx.send(res).is_err() || failed {
                    break;
                }
            }
        })
        .map_err(sync::Error::Io)?;
    guard.write_tx = Some(write_tx);

    let (line_tx, line_rx) = mpsc::sync_channel::<std::io::Result<Vec<u8>>>(1);
    std::thread::Builder::new()
        .name("traces-stream-read".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = Vec::new();
                let res = (&mut reader)
                    .take(sync::MAX_BYTES as u64 + 1)
                    .read_until(b'\n', &mut buf);
                match res {
                    Ok(0) => break,
                    Ok(_) => {
                        if line_tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = line_tx.send(Err(error));
                        break;
                    }
                }
            }
        })
        .map_err(sync::Error::Io)?;

    let mut more = true;
    for round in 0..ROUNDS {
        if cancelled.load(Ordering::Acquire) {
            break;
        }
        let request = readers
            .with_read_only(|store| store.sync_request(route))?
            .ok_or(sheprd_traces::Error::NoStateDirectory)?;
        let mut input = sync::encode(&request)?;
        input.push(b'\n');
        let deadline = Instant::now() + ROUND_TIMEOUT;
        let Some(tx) = guard.write_tx.as_ref() else {
            return Ok(StreamAttempt::Fallback);
        };
        if tx.try_send(input).is_err() {
            if round == 0 {
                return Ok(StreamAttempt::Fallback);
            }
            return Err(
                sync::Error::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)).into(),
            );
        }
        match recv_until(&write_done_rx, deadline, cancelled) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                if round == 0 {
                    return Ok(StreamAttempt::Fallback);
                }
                return Err(sync::Error::Io(error).into());
            }
            Err(StreamWaitError::Cancelled) => {
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::Interrupted)).into(),
                );
            }
            Err(StreamWaitError::TimedOut) => {
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut)).into(),
                );
            }
            Err(StreamWaitError::Disconnected) => {
                if round == 0 {
                    return Ok(StreamAttempt::Fallback);
                }
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)).into(),
                );
            }
        }
        let line = match recv_until(&line_rx, deadline, cancelled) {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(error)) => return Err(sync::Error::Io(error).into()),
            Err(StreamWaitError::Cancelled) => {
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::Interrupted)).into(),
                );
            }
            Err(StreamWaitError::TimedOut) => {
                return Err(
                    sync::Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut)).into(),
                );
            }
            Err(StreamWaitError::Disconnected) => {
                if round == 0 {
                    return Ok(StreamAttempt::Fallback);
                }
                return Err(sync::Error::Io(std::io::Error::from(
                    std::io::ErrorKind::UnexpectedEof,
                ))
                .into());
            }
        };
        if line.len() > sync::MAX_BYTES {
            return Err(sync::Error::Limit.into());
        }
        let reply: sync::Response = sync::decode(&line)?;
        let route_owned = route.to_owned();
        let now = chrono::Utc::now().timestamp_millis();
        more = writer
            .write_low(move |store| store.sync_complete(&route_owned, &request, reply, now))?;
        if !more {
            break;
        }
    }
    guard.graceful = true;
    Ok(StreamAttempt::Done(more))
}

#[cfg(test)]
mod tests;
