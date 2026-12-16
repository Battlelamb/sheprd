//! Stream 0 host server lifecycle, client accept/event fan-out, holder/chat
//! supervision, and graceful shutdown.

use std::{
    collections::HashMap,
    io::{BufReader, BufWriter, Write},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crossbeam_channel::{Receiver, Sender, bounded};
use sheprd_client::private_endpoint::{Connection, Listener, release};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{AgentStatus, Process, PromptMark, ResumeReport},
    paths::{DaemonInfo, DaemonPaths},
    protocol::{
        ChatRecord, ClientFrame, CommandId, EndpointId, Event, EventKind,
        REVISION as PROTOCOL_REVISION, Reply, RevivalStatus, RunState, ServerFrame, ShutdownKind,
        TerminalId, TerminalRecord, ThreadId, VERSION as PROTOCOL_VERSION, Welcome, read_frame,
        write_frame, write_frame_buffered,
    },
    store::Store,
};

use super::{
    Error, Result,
    chat::{ChatEvent, ChatLauncher, ChatWorkerHandle},
    events::EventBus,
    lock::{DaemonLock, remove_info, write_info},
    pty::{HolderEvent, HolderHandle, PtyLauncher},
    revival::{RevivalConfig, run_startup_revival},
};

const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_OUTBOX: usize = 512;
const SUPERVISOR_QUEUE: usize = 512;

/// Condvar-backed wake signal so sleeping waits (like `wait_for_network`)
/// terminate immediately on shutdown instead of blocking `daemon stop`.
#[derive(Default)]
pub(crate) struct ShutdownSignal {
    stopped: Mutex<bool>,
    condvar: Condvar,
}

impl ShutdownSignal {
    pub(crate) fn trigger(&self) {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        *stopped = true;
        drop(stopped);
        self.condvar.notify_all();
    }

    /// Waits up to `duration` for shutdown to be triggered. Returns `true` if
    /// shutdown was triggered, or `false` if `duration` elapsed.
    pub(crate) fn wait_timeout(&self, duration: Duration) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        if *stopped {
            return true;
        }
        let (stopped, _) = self
            .condvar
            .wait_timeout_while(stopped, duration, |s| !*s)
            .unwrap_or_else(PoisonError::into_inner);
        *stopped
    }
}

/// Coordinates concurrent retries of the same mutating [`CommandId`] so the
/// command executes once and waiting retries receive its exact [`Reply`].
pub(crate) struct InFlightReply {
    slot: Mutex<Option<Option<Reply>>>,
    ready: Condvar,
}

impl InFlightReply {
    pub(crate) fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn finish(&self, reply: Option<Reply>) {
        let mut guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = Some(reply);
        drop(guard);
        self.ready.notify_all();
    }

    pub(crate) fn wait(&self) -> Option<Reply> {
        let guard = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        let guard = self
            .ready
            .wait_while(guard, |slot| slot.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        guard.as_ref().and_then(Clone::clone)
    }
}

/// Per-`ThreadId` launch gate serializing `WakeChat` and startup revival so
/// they never race to probe, spawn, or stop the same detached chat worker.
pub(crate) struct InFlightChatLaunch {
    done: Mutex<bool>,
    ready: Condvar,
}

impl InFlightChatLaunch {
    fn new() -> Self {
        Self {
            done: Mutex::new(false),
            ready: Condvar::new(),
        }
    }

    fn finish(&self) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        *done = true;
        drop(done);
        self.ready.notify_all();
    }

    fn wait(&self) {
        let done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        drop(
            self.ready
                .wait_while(done, |d| !*d)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

/// RAII guard holding exclusive launch/attach ownership for one [`ThreadId`].
pub(crate) struct ChatLaunchGuard<'a> {
    daemon: &'a SharedDaemon,
    thread_id: ThreadId,
    slot: Arc<InFlightChatLaunch>,
}

impl Drop for ChatLaunchGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.daemon.lock_state();
        state.in_flight_chat_launches.remove(&self.thread_id);
        drop(state);
        self.slot.finish();
    }
}

/// Configuration for starting one daemon instance.
pub(crate) struct DaemonConfig {
    pub paths: DaemonPaths,
    pub boot_id: BootId,
    pub pty_launcher: Arc<dyn PtyLauncher>,
    pub chat_launcher: Arc<dyn ChatLauncher>,
    pub revival: RevivalConfig,
    /// When `true`, skips installing process-wide OS signal handlers (used in tests).
    #[cfg_attr(not(unix), allow(dead_code))]
    pub in_process: bool,
}

/// Mutable state owned under one mutex so `Store`, `EventBus`, live handle
/// maps, and in-flight command claims stay strictly serialized with no gaps.
pub(crate) struct DaemonState {
    pub store: Store,
    pub events: EventBus,
    pub holders: HashMap<TerminalId, Arc<HolderHandle>>,
    pub live_meta: HashMap<TerminalId, (Option<Process>, Option<String>)>,
    pub chats: HashMap<ThreadId, Arc<ChatWorkerHandle>>,
    pub in_flight: HashMap<CommandId, Arc<InFlightReply>>,
    pub in_flight_chat_launches: HashMap<ThreadId, Arc<InFlightChatLaunch>>,
    pub revival: Option<RevivalStatus>,
    pub last_shutdown: Option<(ShutdownKind, i64)>,
}

/// Shared daemon kernel accessible to connection handlers, RPC dispatch,
/// supervisor threads, and startup revival workers.
pub(crate) struct SharedDaemon {
    pub paths: DaemonPaths,
    pub boot_id: BootId,
    pub started_at: Instant,
    pub pty_launcher: Arc<dyn PtyLauncher>,
    pub chat_launcher: Arc<dyn ChatLauncher>,
    pub shutting_down: AtomicBool,
    pub shutdown_signal: ShutdownSignal,
    pub shutdown_kind: Mutex<Option<ShutdownKind>>,
    state: Mutex<DaemonState>,
    pub(super) holder_events_tx: Sender<HolderEvent>,
    pub(super) chat_events_tx: Sender<ChatEvent>,
}

impl SharedDaemon {
    pub(crate) fn lock_state(&self) -> MutexGuard<'_, DaemonState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub(crate) fn request_shutdown(&self, kind: ShutdownKind) {
        let mut slot = self
            .shutdown_kind
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(kind);
        }
        drop(slot);
        self.shutting_down.store(true, Ordering::Release);
        self.shutdown_signal.trigger();
        // Unblock the accept loop immediately.
        if let Ok(socket_path) = self.paths.daemon_socket_path() {
            let _ = Connection::connect(&socket_path, Duration::from_millis(100));
        }
    }

    /// Acquires exclusive launch/attach ownership for `thread_id`, waiting if
    /// another operation (`WakeChat` or startup revival) is currently launching
    /// or attaching to the same chat.
    pub(crate) fn claim_chat_launch(&self, thread_id: ThreadId) -> ChatLaunchGuard<'_> {
        loop {
            let claim = {
                let mut state = self.lock_state();
                if let Some(existing) = state.in_flight_chat_launches.get(&thread_id).cloned() {
                    Err(existing)
                } else {
                    let slot = Arc::new(InFlightChatLaunch::new());
                    state
                        .in_flight_chat_launches
                        .insert(thread_id, Arc::clone(&slot));
                    Ok(slot)
                }
            };
            match claim {
                Ok(slot) => {
                    return ChatLaunchGuard {
                        daemon: self,
                        thread_id,
                        slot,
                    };
                }
                Err(waiter) => waiter.wait(),
            }
        }
    }

    pub(crate) fn emit_event(&self, kind: EventKind) -> Event {
        let mut state = self.lock_state();
        let event = state.events.publish(kind);
        let _ = state.store.set_event_seq(event.seq);
        event
    }

    pub(crate) fn set_revival_progress(&self, status: RevivalStatus) {
        let mut state = self.lock_state();
        state.revival = Some(status);
        let event = state.events.publish(EventKind::RevivalProgress {
            total: status.total,
            completed: status.completed,
            failed: status.failed,
        });
        let _ = state.store.set_event_seq(event.seq);
    }

    pub(crate) fn register_holder(&self, record: TerminalRecord, handle: Arc<HolderHandle>) {
        let mut state = self.lock_state();
        let _ = state.store.upsert_terminal(&record);
        state.holders.insert(record.id.clone(), handle);
        let event = state
            .events
            .publish(EventKind::TerminalUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
    }

    /// Registers a revived/reattached PTY holder only if its terminal record
    /// still exists and has NOT been closed meanwhile. If the user killed or
    /// removed the terminal while revival was in flight, stops the newly
    /// launched holder (when `stop_if_stale` is `true`) and returns `false`.
    pub(crate) fn register_revived_holder(
        &self,
        terminal_id: &TerminalId,
        update: impl FnOnce(&mut TerminalRecord),
        handle: Arc<HolderHandle>,
        stop_if_stale: bool,
    ) -> bool {
        let mut state = self.lock_state();
        let current = state.store.get_terminal(terminal_id).ok().flatten();
        let Some(mut record) = current.filter(|rec| !rec.closed) else {
            drop(state);
            if stop_if_stale {
                handle.kill();
            } else {
                handle.detach_preserving_shell();
            }
            return false;
        };
        if state.holders.contains_key(terminal_id) {
            drop(state);
            if stop_if_stale {
                handle.kill();
            } else {
                handle.detach_preserving_shell();
            }
            return false;
        }
        update(&mut record);
        let _ = state.store.upsert_terminal(&record);
        state.holders.insert(record.id.clone(), handle);
        let event = state
            .events
            .publish(EventKind::TerminalUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
        true
    }

    /// Updates a terminal record during revival only if it still exists and is
    /// not closed, preventing stale revival state from resurrecting killed shells.
    pub(crate) fn update_revived_terminal_if_active(
        &self,
        terminal_id: &TerminalId,
        update: impl FnOnce(&mut TerminalRecord),
    ) -> bool {
        let mut state = self.lock_state();
        let Some(mut record) = state
            .store
            .get_terminal(terminal_id)
            .ok()
            .flatten()
            .filter(|rec| !rec.closed)
        else {
            return false;
        };
        update(&mut record);
        let _ = state.store.upsert_terminal(&record);
        let event = state
            .events
            .publish(EventKind::TerminalUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
        true
    }

    pub(crate) fn register_chat_worker(&self, record: ChatRecord, handle: Arc<ChatWorkerHandle>) {
        let mut state = self.lock_state();
        let _ = state.store.upsert_chat(&record);
        state.chats.insert(record.thread_id, handle);
        let event = state
            .events
            .publish(EventKind::ChatUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
    }

    /// Registers a revived/reattached chat worker only if its record still
    /// exists, is not archived, and does not already have a live worker.
    /// If the user deleted or archived the chat while revival was in flight,
    /// detaches (and stops a newly spawned worker when `stop_if_stale` is `true`).
    pub(crate) fn register_revived_chat(
        &self,
        thread_id: &ThreadId,
        endpoint_id: &EndpointId,
        update: impl FnOnce(&mut ChatRecord),
        handle: Arc<ChatWorkerHandle>,
        stop_if_stale: bool,
    ) -> bool {
        let mut state = self.lock_state();
        let current = state.store.get_chat(thread_id).ok().flatten();
        let Some(mut record) = current.filter(|rec| !rec.archived) else {
            let pid = handle.pid;
            drop(state);
            handle.detach_preserving_worker();
            if stop_if_stale {
                self.chat_launcher.stop_worker(pid, endpoint_id);
            }
            return false;
        };
        if state.chats.contains_key(thread_id) {
            // Another live observer is already attached to this chat; detach
            // only our duplicate observer connection and NEVER stop the shared worker.
            drop(state);
            handle.detach_preserving_worker();
            return false;
        }
        update(&mut record);
        let _ = state.store.upsert_chat(&record);
        state.chats.insert(record.thread_id, handle);
        let event = state
            .events
            .publish(EventKind::ChatUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
        true
    }

    /// Updates a chat record during revival only if it still exists and is not
    /// archived, preventing stale revival state from recreating deleted chats.
    pub(crate) fn update_revived_chat_if_active(
        &self,
        thread_id: &ThreadId,
        update: impl FnOnce(&mut ChatRecord),
    ) -> bool {
        let mut state = self.lock_state();
        let Some(mut record) = state
            .store
            .get_chat(thread_id)
            .ok()
            .flatten()
            .filter(|rec| !rec.archived)
        else {
            return false;
        };
        update(&mut record);
        let _ = state.store.upsert_chat(&record);
        let event = state
            .events
            .publish(EventKind::ChatUpserted(Box::new(record)));
        let _ = state.store.set_event_seq(event.seq);
        true
    }

    /// Gracefully stamps shutdown metadata into SQLite and disconnects from
    /// all detached holders/workers WITHOUT killing them.
    pub(crate) fn finalize_shutdown(&self) {
        let kind = self
            .shutdown_kind
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or(ShutdownKind::Graceful);
        let now = now_unix_ms();
        let (holders, chats) = {
            let mut state = self.lock_state();
            let _ = state.store.record_shutdown(kind, now);
            let _ = state.store.set_event_seq(state.events.current_seq());
            let _ = state.store.wal_checkpoint_truncate();
            let holders: Vec<Arc<HolderHandle>> = state.holders.drain().map(|(_, h)| h).collect();
            let chats: Vec<Arc<ChatWorkerHandle>> = state.chats.drain().map(|(_, c)| c).collect();
            (holders, chats)
        };
        for holder in holders {
            holder.detach_preserving_shell();
        }
        for chat in chats {
            chat.detach_preserving_worker();
        }
    }
}

/// Handle to a running daemon instance (used both by foreground `serve` and in-process tests).
pub(crate) struct DaemonHandle {
    pub shared: Arc<SharedDaemon>,
    accept_thread: Option<JoinHandle<()>>,
    supervisor_thread: Option<JoinHandle<()>>,
    revival_thread: Option<JoinHandle<()>>,
    _lock: DaemonLock,
}

impl DaemonHandle {
    /// Starts the daemon server, acquires `daemon.lock`, writes `daemon.json`,
    /// binds `daemon.sock`, and spawns supervisor + boot revival threads.
    pub(crate) fn start(config: DaemonConfig) -> Result<Self> {
        config.paths.ensure_layout()?;
        let lock = DaemonLock::acquire(&config.paths.lock_path(), &config.paths.info_path())?;
        let mut store = Store::open(&config.paths.db_path())?;

        let previous_boot = store.boot_id()?;
        let last_shutdown = store.last_shutdown()?;
        let previous_shutdown_kind = last_shutdown
            .map(|(kind, _)| kind)
            .unwrap_or(ShutdownKind::Unexpected);
        // Clear shutdown marker while live so an unexpected crash/power-loss
        // leaves no graceful stamp on next boot.
        if previous_boot.is_some() {
            let _ = store.clear_shutdown_marker();
        }
        store.set_boot_id(&config.boot_id)?;
        let initial_seq = store.event_seq()?;

        let socket_path = config.paths.daemon_socket_path()?;
        #[cfg(unix)]
        if socket_path.exists() {
            release(&socket_path);
        }
        let listener = Listener::bind(&socket_path).map_err(|source| Error::Bind {
            path: socket_path.clone(),
            source,
        })?;

        let info = DaemonInfo {
            boot_id: config.boot_id.clone(),
            pid: std::process::id(),
            protocol_revision: PROTOCOL_REVISION,
            protocol_version: PROTOCOL_VERSION,
            started_at: now_unix_ms(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        };
        write_info(&config.paths.info_path(), &info)?;

        let (holder_tx, holder_rx) = bounded::<HolderEvent>(SUPERVISOR_QUEUE);
        let (chat_tx, chat_rx) = bounded::<ChatEvent>(SUPERVISOR_QUEUE);

        let shared = Arc::new(SharedDaemon {
            paths: config.paths.clone(),
            boot_id: config.boot_id.clone(),
            started_at: Instant::now(),
            pty_launcher: config.pty_launcher,
            chat_launcher: config.chat_launcher,
            shutting_down: AtomicBool::new(false),
            shutdown_signal: ShutdownSignal::default(),
            shutdown_kind: Mutex::new(None),
            state: Mutex::new(DaemonState {
                store,
                events: EventBus::new(initial_seq),
                holders: HashMap::new(),
                live_meta: HashMap::new(),
                chats: HashMap::new(),
                in_flight: HashMap::new(),
                in_flight_chat_launches: HashMap::new(),
                revival: None,
                last_shutdown,
            }),
            holder_events_tx: holder_tx.clone(),
            chat_events_tx: chat_tx.clone(),
        });

        // Block SIGTERM/SIGINT before spawning worker threads so every thread
        // inherits the mask and only `daemon-signals` catches them cleanly.
        #[cfg(unix)]
        let blocked_signals = if config.in_process {
            None
        } else {
            block_shutdown_signals()
        };

        let supervisor_thread = spawn_supervisor(Arc::clone(&shared), holder_rx, chat_rx)?;

        let revival_thread = {
            let daemon = Arc::clone(&shared);
            let revival_cfg = config.revival;
            thread::Builder::new()
                .name("daemon-revival".to_owned())
                .spawn(move || {
                    run_startup_revival(
                        daemon,
                        revival_cfg,
                        previous_shutdown_kind,
                        holder_tx,
                        chat_tx,
                    );
                })?
        };

        let accept_thread = {
            let daemon = Arc::clone(&shared);
            thread::Builder::new()
                .name("daemon-accept".to_owned())
                .spawn(move || {
                    accept_loop(listener, daemon);
                })?
        };

        #[cfg(unix)]
        if let Some(signals) = blocked_signals {
            spawn_signal_watcher(signals, Arc::clone(&shared));
        }

        Ok(Self {
            shared,
            accept_thread: Some(accept_thread),
            supervisor_thread: Some(supervisor_thread),
            revival_thread: Some(revival_thread),
            _lock: lock,
        })
    }

    /// Blocks until startup revival completes (useful in deterministic tests).
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn wait_for_revival(&mut self) {
        if let Some(handle) = self.revival_thread.take() {
            let _ = handle.join();
        }
    }

    /// Blocks until the daemon shuts down cleanly, then finalizes state and removes files.
    pub(crate) fn wait_until_stopped(mut self) {
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        self.cleanup();
    }

    /// Initiates graceful shutdown and waits for all background threads to finish.
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn shutdown(mut self, kind: ShutdownKind) {
        self.shared.request_shutdown(kind);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        self.cleanup();
    }

    /// Simulates an abrupt `SIGKILL` / daemon crash in tests: closes the accept
    /// socket and drops lock WITHOUT recording `ShutdownKind::Graceful` and
    /// WITHOUT killing detached holders/workers!
    #[cfg(all(test, unix))]
    pub(crate) fn simulate_crash(mut self) {
        self.shared.shutting_down.store(true, Ordering::Release);
        self.shared.shutdown_signal.trigger();
        if let Ok(socket_path) = self.shared.paths.daemon_socket_path() {
            let _ = Connection::connect(&socket_path, Duration::from_millis(100));
        }
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.revival_thread.take() {
            let _ = handle.join();
        }
        let (holders, chats) = {
            let mut state = self.shared.lock_state();
            let h: Vec<_> = state.holders.drain().map(|(_, h)| h).collect();
            let c: Vec<_> = state.chats.drain().map(|(_, c)| c).collect();
            (h, c)
        };
        for h in holders {
            h.detach_preserving_shell();
        }
        for c in chats {
            c.detach_preserving_worker();
        }
        if let Ok(socket_path) = self.shared.paths.daemon_socket_path() {
            release(&socket_path);
        }
        remove_info(&self.shared.paths.info_path());
    }

    fn cleanup(&mut self) {
        if let Some(handle) = self.revival_thread.take() {
            let _ = handle.join();
        }
        self.shared.finalize_shutdown();
        if let Ok(socket_path) = self.shared.paths.daemon_socket_path() {
            release(&socket_path);
        }
        remove_info(&self.shared.paths.info_path());
        if let Some(handle) = self.supervisor_thread.take() {
            let _ = handle.join();
        }
    }
}

fn accept_loop(listener: Listener, daemon: Arc<SharedDaemon>) {
    while !daemon.is_shutting_down() {
        let Ok(connection) = listener.accept() else {
            if daemon.is_shutting_down() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        if daemon.is_shutting_down() {
            break;
        }
        let daemon = Arc::clone(&daemon);
        let _ = thread::Builder::new()
            .name("daemon-client".to_owned())
            .spawn(move || {
                let _ = serve_client(connection, daemon);
            });
    }
}

fn serve_client(connection: Connection, daemon: Arc<SharedDaemon>) -> Result<()> {
    let (mut reader, writer, closer) = connection.split()?;
    reader.set_timeout(Some(HELLO_TIMEOUT))?;
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);

    let hello = match read_frame::<_, ClientFrame>(&mut reader).map_err(Error::Core)? {
        Some(ClientFrame::Hello(hello)) => hello,
        _ => return Ok(()),
    };
    if hello.version != PROTOCOL_VERSION {
        return Err(Error::Core(
            sheprd_daemon::Error::UnsupportedProtocolVersion {
                found: hello.version,
                supported: PROTOCOL_VERSION,
            },
        ));
    }
    reader.get_mut().set_timeout(None)?;

    let (sub_id, welcome_seq, event_rx) = {
        let mut state = daemon.lock_state();
        state.events.subscribe(hello.after_seq)
    };

    let welcome = ServerFrame::Welcome(Welcome {
        version: PROTOCOL_VERSION,
        revision: PROTOCOL_REVISION,
        boot_id: daemon.boot_id.clone(),
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        seq: welcome_seq,
    });
    write_frame(&mut writer, &welcome).map_err(Error::Core)?;

    let (out_tx, out_rx) = bounded::<ServerFrame>(CLIENT_OUTBOX);
    let writer_closer = closer.try_clone()?;
    let writer_thread = thread::Builder::new()
        .name("daemon-client-out".to_owned())
        .spawn(move || {
            let mut scratch = Vec::with_capacity(4096);
            loop {
                crossbeam_channel::select! {
                    recv(out_rx) -> msg => match msg {
                        Ok(frame) => {
                            if write_frame_buffered(&mut writer, &frame, &mut scratch).is_err()
                                || writer.flush().is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    },
                    recv(event_rx) -> ev => match ev {
                        Ok(event) => {
                            let frame = ServerFrame::Event(event);
                            if write_frame_buffered(&mut writer, &frame, &mut scratch).is_err()
                                || writer.flush().is_err()
                            {
                                break;
                            }
                        }
                        Err(_) => break,
                    },
                }
            }
            writer_closer.close();
        })?;

    while let Ok(Some(frame)) = read_frame::<_, ClientFrame>(&mut reader) {
        let ClientFrame::Request(request) = frame else {
            break;
        };
        let reply = daemon.handle_request(request);
        if out_tx.send(ServerFrame::Reply(reply)).is_err() {
            break;
        }
    }

    daemon.lock_state().events.unsubscribe(sub_id);
    drop(out_tx);
    closer.close();
    let _ = writer_thread.join();
    Ok(())
}

fn spawn_supervisor(
    daemon: Arc<SharedDaemon>,
    holder_rx: Receiver<HolderEvent>,
    chat_rx: Receiver<ChatEvent>,
) -> Result<JoinHandle<()>> {
    Ok(thread::Builder::new()
        .name("daemon-supervisor".to_owned())
        .spawn(move || {
            let tick = crossbeam_channel::tick(Duration::from_millis(50));
            loop {
                if daemon.is_shutting_down() {
                    break;
                }
                crossbeam_channel::select! {
                    recv(holder_rx) -> msg => match msg {
                        Ok(event) => handle_holder_event(&daemon, event),
                        Err(_) => break,
                    },
                    recv(chat_rx) -> msg => match msg {
                        Ok(event) => handle_chat_event(&daemon, event),
                        Err(_) => break,
                    },
                    recv(tick) -> _ => {}
                }
            }
        })?)
}

fn handle_holder_event(daemon: &SharedDaemon, event: HolderEvent) {
    let mut state = daemon.lock_state();
    match event {
        HolderEvent::Meta { id, meta } => {
            if let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
            {
                if let Some(cwd) = meta.cwd {
                    record.cwd = cwd;
                }
                if let Some(title) = meta.title {
                    record.title = Some(title);
                }
                if let Some(report) = meta.osc7577 {
                    record.osc7577 = match report {
                        ResumeReport::Set(cmd) => Some(cmd),
                        ResumeReport::Clear { .. } => None,
                    };
                }
                let entry = state.live_meta.entry(id.clone()).or_default();
                if let Some(fg) = meta.fg_process {
                    entry.0 = Some(fg);
                }
                if let Some(status) = meta.program_status {
                    if status.reporter.is_some() {
                        entry.1 = status.reporter;
                    }
                    record.run_state = match status.state {
                        AgentStatus::Working => RunState::Working,
                        AgentStatus::Blocked => RunState::Blocked,
                        AgentStatus::Idle | AgentStatus::Done => RunState::Idle,
                        AgentStatus::Unknown => {
                            entry.1 = None;
                            RunState::Running
                        }
                    };
                } else if matches!(meta.osc133, Some(PromptMark::PromptStart)) {
                    entry.1 = None;
                    if matches!(
                        record.run_state,
                        RunState::Working | RunState::Blocked | RunState::Idle
                    ) {
                        record.run_state = RunState::Running;
                    }
                }
                record.foreground = entry.0.clone();
                record.reporter = entry.1.clone();
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
        HolderEvent::Exited { id, code, signal } => {
            state.holders.remove(&id);
            state.live_meta.remove(&id);
            if let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
            {
                record.run_state = RunState::Exited;
                record.exit_code = code.or_else(|| signal.map(|s| 128 + s));
                record.holder_pid = None;
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
        HolderEvent::Disconnected { id, clean_detach } => {
            state.holders.remove(&id);
            if !clean_detach
                && !daemon.is_shutting_down()
                && let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
                && record.run_state == RunState::Running
            {
                record.run_state = RunState::Crashed;
                record.holder_pid = None;
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
    }
}

fn handle_chat_event(daemon: &SharedDaemon, event: ChatEvent) {
    let mut state = daemon.lock_state();
    match event {
        ChatEvent::State(update) => {
            if let Some(turn_id) = &update.new_user_turn_id {
                let _ = state.store.reset_auto_resume_for_new_turn(
                    &update.thread_id,
                    Some(turn_id),
                    now_unix_ms(),
                );
            }
            if let Ok(Some(mut record)) = state.store.get_chat(&update.thread_id)
                && !record.archived
            {
                update.apply_to(&mut record);
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_chat(&record);
                let ev = state
                    .events
                    .publish(EventKind::ChatUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
        ChatEvent::Disconnected {
            thread_id,
            clean_detach,
        } => {
            state.chats.remove(&thread_id);
            if !clean_detach
                && !daemon.is_shutting_down()
                && let Ok(Some(mut record)) = state.store.get_chat(&thread_id)
                && !record.archived
            {
                record.worker_pid = None;
                if matches!(record.run_state, RunState::Working | RunState::Resuming) {
                    record.run_state = RunState::Crashed;
                }
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_chat(&record);
                let ev = state
                    .events
                    .publish(EventKind::ChatUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
    }
}

#[cfg(unix)]
fn block_shutdown_signals() -> Option<nix::sys::signal::SigSet> {
    use nix::sys::signal::{SigSet, Signal};
    let mut signals = SigSet::empty();
    signals.add(Signal::SIGINT);
    signals.add(Signal::SIGTERM);
    signals.thread_block().ok().map(|()| signals)
}

#[cfg(unix)]
fn spawn_signal_watcher(signals: nix::sys::signal::SigSet, daemon: Arc<SharedDaemon>) {
    let _ = thread::Builder::new()
        .name("daemon-signals".to_owned())
        .spawn(move || {
            if signals.wait().is_ok() {
                daemon.request_shutdown(ShutdownKind::Graceful);
            }
        });
}

pub(crate) fn now_unix_ms() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
