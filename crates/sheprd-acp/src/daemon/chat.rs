//! Detached chat worker supervision (`ChatLauncher`, `ChatWorkerHandle`).
//!
//! Each live chat runs in its own detached `sheprd-acp --headless` process
//! (separate process group/session), listening on its private `EndpointId`
//! socket. The daemon connects, reads the initial `Welcome` and `Snapshot`
//! synchronously so state registration never races with live updates, and then
//! spawns a background observer thread mirroring `run_state`, `session_id`,
//! `last_tool`, `blocked_reason`, `queued_prompts`, and new user turns into
//! SQLite and Stream 0 events.

use std::{
    collections::HashMap,
    io::{self, BufReader, BufWriter},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Sender, bounded};
use sheprd_chat_protocol::{
    Agent, Change, ClientKind, ClientMessage, Command, CommandId, ENDPOINT_ENV, EndpointId,
    EntryKind, REVISION as CHAT_REVISION, Rejection, ServerMessage, Status, ToolStatus, Transcript,
    VERSION as CHAT_VERSION, handoff, read_frame, thread as chat_thread, write_frame,
};
use sheprd_client::private_endpoint::{Closer, Connection, Reader, Writer};
use sheprd_daemon::protocol::{ChatRecord, RunState, ThreadId};

use super::{
    Error, Result,
    pty::{is_endpoint_unavailable, is_pipe_busy, set_read_timeout, spawn_detached},
    server::ShutdownSignal,
};

const CHAT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CHAT_WELCOME_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const SESSION_OPEN_TIMEOUT: Duration = Duration::from_secs(15);

static NEXT_CHAT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);

/// Launch specification for a detached `sheprd-acp` chat worker.
#[derive(Clone, Debug)]
pub(crate) struct SpawnChatSpec {
    pub thread_id: ThreadId,
    pub endpoint_id: EndpointId,
    pub cwd: String,
    pub agent: Agent,
    pub adapter: u32,
    pub resume_session_id: Option<String>,
    pub continue_from: Option<String>,
    pub find_file: Option<String>,
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub title: Option<String>,
}

/// Live connection to a detached chat worker's attach socket.
pub(crate) struct AttachedChat {
    pub pid: Option<u32>,
    pub connection: Connection,
}

/// Result of waiting for a worker's initial session open after `Welcome`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionOpenOutcome {
    /// Worker reported an active/ready session (`Idle`, `Working`, or `Blocked`).
    Opened,
    /// Worker reported `Status::Failed` / `Status::Exited` or disconnected before opening.
    Failed,
}

/// Incremental state observed from one detached chat worker.
#[derive(Clone, Debug)]
pub(crate) struct ChatStateUpdate {
    pub thread_id: ThreadId,
    pub session_id: Option<String>,
    pub run_state: RunState,
    pub last_tool: Option<String>,
    pub blocked_reason: Option<String>,
    pub queued_prompts: Vec<String>,
    pub title: Option<String>,
    /// True once the worker's transcript already holds a user turn or queued prompt.
    pub has_user_activity: bool,
    /// Populated when a new user prompt starts a fresh turn (resets reboot loop breaker).
    pub new_user_turn_id: Option<String>,
}

impl ChatStateUpdate {
    /// Merges observed worker state into `record` without clobbering fields
    /// that the worker did not report.
    pub(crate) fn apply_to(&self, record: &mut ChatRecord) {
        if self.session_id.is_some() {
            record.session_id.clone_from(&self.session_id);
        }
        if self.title.is_some() {
            record.title.clone_from(&self.title);
        }
        record.run_state = self.run_state;
        if self.last_tool.is_some() {
            record.last_tool.clone_from(&self.last_tool);
        }
        record.blocked_reason.clone_from(&self.blocked_reason);
        record.queued_prompts.clone_from(&self.queued_prompts);
    }
}

/// Events forwarded from a [`ChatWorkerHandle`] watcher thread to the daemon.
#[derive(Clone, Debug)]
pub(crate) enum ChatEvent {
    State {
        connection_id: u64,
        update: Box<ChatStateUpdate>,
    },
    Disconnected {
        thread_id: ThreadId,
        connection_id: u64,
        clean_detach: bool,
    },
}

/// Abstraction for spawning, probing, and explicitly stopping detached chat workers.
pub(crate) trait ChatLauncher: Send + Sync {
    fn spawn(&self, spec: &SpawnChatSpec) -> Result<AttachedChat>;
    fn probe_and_attach(&self, endpoint_id: &EndpointId) -> Result<Option<AttachedChat>>;
    fn stop_worker(&self, pid: Option<u32>, endpoint_id: &EndpointId);
}

/// Production launcher that starts detached `sheprd-acp --headless` workers.
#[derive(Debug, Default)]
pub(crate) struct ProcessChatLauncher;

impl ProcessChatLauncher {
    fn socket_path(&self, endpoint_id: &EndpointId) -> Option<PathBuf> {
        sheprd_chat_protocol::endpoint_address(endpoint_id)
    }
}

impl ChatLauncher for ProcessChatLauncher {
    fn spawn(&self, spec: &SpawnChatSpec) -> Result<AttachedChat> {
        let exe = std::env::current_exe().map_err(|source| Error::ChatLaunch { source })?;
        let mut command = sheprd_client::new_command(exe);
        command
            .arg("--headless")
            .arg("--cwd")
            .arg(&spec.cwd)
            // Always pass the daemon's thread ID (supported for fresh headless
            // built-in chats as well as `--resume`), so thread journals and
            // handoff fallbacks always share one canonical ThreadId.
            .arg("--thread")
            .arg(spec.thread_id.to_string())
            .env(ENDPOINT_ENV, spec.endpoint_id.as_str())
            // Detached daemon workers are not owned by a Herdr or tmux pane.
            .env_remove("HERDR_PANE_ID")
            .env_remove("HC_TERMINAL_ID")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if spec.adapter != 0 {
            command.arg("--acp");
        }
        if let Some(find_file) = &spec.find_file {
            command
                .arg(sheprd_chat_protocol::find::FILE_OPTION)
                .arg(find_file);
        }
        if let Some(session_id) = &spec.resume_session_id {
            command.arg("--resume").arg(session_id);
        } else if let Some(continue_from) = &spec.continue_from {
            command
                .arg(chat_thread::continuation::OPTION)
                .arg(continue_from);
        }
        command.arg(spec.agent.name());

        let child = spawn_detached(&mut command).map_err(|source| Error::ChatLaunch { source })?;
        let pid = child.id();

        let Some(address) = self.socket_path(&spec.endpoint_id) else {
            self.stop_worker(Some(pid), &spec.endpoint_id);
            return Err(Error::ChatLaunch {
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "no private chat endpoint directory available",
                ),
            });
        };
        let connection = match wait_for_chat_socket(&address, CHAT_CONNECT_TIMEOUT) {
            Ok(connection) => connection,
            Err(error) => {
                self.stop_worker(Some(pid), &spec.endpoint_id);
                return Err(error);
            }
        };
        Ok(AttachedChat {
            pid: Some(pid),
            connection,
        })
    }

    fn probe_and_attach(&self, endpoint_id: &EndpointId) -> Result<Option<AttachedChat>> {
        let Some(address) = self.socket_path(endpoint_id) else {
            return Ok(None);
        };
        let peer_pid = probe_socket_peer_pid(&address);
        match Connection::connect(&address, Duration::from_millis(300)) {
            Ok(connection) => Ok(Some(AttachedChat {
                pid: peer_pid,
                connection,
            })),
            Err(error) if is_endpoint_unavailable(&error) => Ok(None),
            Err(error) => Err(Error::Io(error)),
        }
    }

    fn stop_worker(&self, pid: Option<u32>, endpoint_id: &EndpointId) {
        let Some(pid) = pid else {
            return;
        };
        // Never kill a potentially reused PID unless the worker's own private
        // endpoint is still live AND the process image still matches our binary.
        let Some(address) = self.socket_path(endpoint_id) else {
            return;
        };
        if Connection::connect(&address, Duration::from_millis(200)).is_err() {
            return;
        }
        let Ok(expected_exe) = std::env::current_exe() else {
            return;
        };
        #[cfg(unix)]
        if unix_pid_matches_exe(pid, &expected_exe) {
            super::lock::stop_process_and_wait(pid, Duration::from_secs(2));
        }
        #[cfg(windows)]
        crate::pty::windows::terminate_pid_matching_exe(pid, &expected_exe);
        #[cfg(not(any(unix, windows)))]
        let _ = (pid, expected_exe);
    }
}

#[cfg(target_os = "linux")]
fn unix_pid_matches_exe(pid: u32, expected_exe: &Path) -> bool {
    let Ok(actual) = std::fs::canonicalize(format!("/proc/{pid}/exe")) else {
        return false;
    };
    let Ok(expected) = std::fs::canonicalize(expected_exe) else {
        return false;
    };
    actual == expected
}

#[cfg(target_os = "macos")]
fn unix_pid_matches_exe(pid: u32, expected_exe: &Path) -> bool {
    use sysinfo::{Pid as SysPid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let sys_pid = SysPid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[sys_pid]),
        false,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let Some(actual) = system.process(sys_pid).and_then(|p| p.exe()) else {
        return false;
    };
    let Ok(actual) = std::fs::canonicalize(actual) else {
        return false;
    };
    let Ok(expected) = std::fs::canonicalize(expected_exe) else {
        return false;
    };
    actual == expected
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn unix_pid_matches_exe(_pid: u32, _expected_exe: &Path) -> bool {
    false
}

fn wait_for_chat_socket(address: &Path, timeout: Duration) -> Result<Connection> {
    let deadline = Instant::now() + timeout;
    loop {
        match Connection::connect(address, Duration::from_millis(300)) {
            Ok(connection) => return Ok(connection),
            Err(error)
                if (is_endpoint_unavailable(&error) || is_pipe_busy(&error))
                    && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(Error::ChatLaunch { source: error }),
        }
    }
}

type PendingAcks = Arc<Mutex<HashMap<CommandId, Sender<Result<Option<Rejection>>>>>>;

/// Live observer + command handle attached to one detached chat worker.
pub(crate) struct ChatWorkerHandle {
    pub connection_id: u64,
    pub pid: Option<u32>,
    writer: Mutex<BufWriter<Writer>>,
    closer: Closer,
    detached_cleanly: Arc<AtomicBool>,
    confirmed_session_id: Arc<Mutex<Option<String>>>,
    state_watch: Arc<(Mutex<RunState>, Condvar)>,
    pending_acks: PendingAcks,
}

/// Staged observer returned by [`ChatWorkerHandle::connect_and_snapshot`].
///
/// The background reader thread is NOT started until [`ChatObserver::start`]
/// is called, guaranteeing the daemon registers the chat record and applies
/// `initial_state` BEFORE any subsequent live `Change` frames are processed.
pub(crate) struct ChatObserver {
    thread_id: ThreadId,
    connection_id: u64,
    reader: BufReader<Reader>,
    tracker: WorkerTracker,
    detached_cleanly: Arc<AtomicBool>,
    confirmed_session_id: Arc<Mutex<Option<String>>>,
    state_watch: Arc<(Mutex<RunState>, Condvar)>,
    pending_acks: PendingAcks,
}

impl ChatObserver {
    /// Spawns the background observer thread forwarding live worker updates to `events`.
    pub(crate) fn start(mut self, events: Sender<ChatEvent>) -> Result<()> {
        let thread_id = self.thread_id;
        let connection_id = self.connection_id;
        thread::Builder::new()
            .name(format!("daemon-chat-{thread_id}"))
            .spawn(move || {
                while let Ok(Some(message)) = read_frame::<_, ServerMessage>(&mut self.reader) {
                    if let ServerMessage::Ack { id, rejected } = &message
                        && let Some(tx) = self
                            .pending_acks
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .remove(id)
                    {
                        let _ = tx.send(Ok(*rejected));
                    }
                    if let Some(update) = self.tracker.apply(message) {
                        if let Some(sid) = &update.session_id {
                            let mut guard = self
                                .confirmed_session_id
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *guard = Some(sid.clone());
                        }
                        {
                            let (lock, cvar) = &*self.state_watch;
                            let mut state = lock
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *state = update.run_state;
                            cvar.notify_all();
                        }
                        let _ = events.send(ChatEvent::State {
                            connection_id,
                            update: Box::new(update),
                        });
                    }
                }
                for (_, tx) in self
                    .pending_acks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .drain()
                {
                    let _ = tx.send(Err(Error::Handshake(
                        "chat worker disconnected before Ack".to_owned(),
                    )));
                }
                let clean_detach = self.detached_cleanly.load(Ordering::Acquire);
                {
                    let (lock, cvar) = &*self.state_watch;
                    let mut state = lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !clean_detach && !matches!(*state, RunState::Exited | RunState::Crashed) {
                        *state = RunState::Lost;
                    }
                    cvar.notify_all();
                }
                let _ = events.send(ChatEvent::Disconnected {
                    thread_id,
                    connection_id,
                    clean_detach,
                });
            })?;
        Ok(())
    }
}

/// Result of completing the chat worker handshake and reading its initial state.
pub(crate) struct HandshakenChat {
    pub handle: Arc<ChatWorkerHandle>,
    pub initial_state: ChatStateUpdate,
    pub open_outcome: SessionOpenOutcome,
    pub observer: ChatObserver,
}

impl HandshakenChat {
    /// Sends `command` to the worker and synchronously awaits its matching
    /// [`ServerMessage::Ack`] before the background observer thread starts,
    /// folding any interleaved worker updates into `initial_state`.
    pub(crate) fn send_command_await_ack(&mut self, command: Command) -> Result<Option<Rejection>> {
        let cmd_id = self.handle.send_command(command)?;
        let deadline = Instant::now() + CHAT_WELCOME_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let _ = self.observer.reader.get_mut().set_timeout(None);
                return Err(Error::Handshake(
                    "timed out waiting for chat worker Ack".to_owned(),
                ));
            }
            set_read_timeout(self.observer.reader.get_mut(), Some(left))?;
            match read_frame::<_, ServerMessage>(&mut self.observer.reader) {
                Ok(Some(ServerMessage::Ack { id, rejected })) if id == cmd_id => {
                    set_read_timeout(self.observer.reader.get_mut(), None)?;
                    return Ok(rejected);
                }
                Ok(Some(message)) => {
                    if let Some(update) = self.observer.tracker.apply(message) {
                        if let Some(sid) = &update.session_id {
                            let mut guard = self
                                .observer
                                .confirmed_session_id
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *guard = Some(sid.clone());
                        }
                        {
                            let (lock, cvar) = &*self.observer.state_watch;
                            let mut state = lock
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            *state = update.run_state;
                            cvar.notify_all();
                        }
                        self.initial_state = update;
                    }
                }
                Ok(None) => {
                    let _ = self.observer.reader.get_mut().set_timeout(None);
                    return Err(Error::Handshake("chat worker closed before Ack".to_owned()));
                }
                Err(error) => {
                    let _ = self.observer.reader.get_mut().set_timeout(None);
                    return Err(error.into());
                }
            }
        }
    }
}

impl ChatWorkerHandle {
    /// Performs the `sheprd_chat_protocol` handshake, synchronously reads the
    /// worker's initial `Snapshot`, and (when `wait_for_open` is `true`) waits
    /// until `Status::Starting` resolves to an opened or failed state.
    ///
    /// When `expected_session_id` is `Some(id)` and `wait_for_open` is `true`,
    /// an opened worker whose reported session ID does not match `id` is also
    /// treated as [`SessionOpenOutcome::Failed`] so revival falls back to saved
    /// handoff history instead of continuing a blank session.
    ///
    /// Call [`ChatObserver::start`] only AFTER registering the chat record in
    /// `Store` so the first updates can never be dropped or overwritten.
    pub(crate) fn connect_and_snapshot(
        thread_id: ThreadId,
        attached: AttachedChat,
        wait_for_open: bool,
        expected_session_id: Option<&str>,
    ) -> Result<HandshakenChat> {
        let (mut reader, writer, closer) = attached.connection.split()?;
        let mut writer = BufWriter::new(writer);
        let hello = ClientMessage::Hello {
            client: ClientKind::Cli,
            revision: CHAT_REVISION,
            since: None,
            version: CHAT_VERSION,
            drafts: false,
            auth: false,
            viewed: false,
            initial_tail: 64,
            lazy_media: false,
        };
        write_frame(&mut writer, &hello)?;

        set_read_timeout(&mut reader, Some(CHAT_WELCOME_TIMEOUT))?;
        let mut reader = BufReader::new(reader);
        match read_frame::<_, ServerMessage>(&mut reader)? {
            Some(ServerMessage::Welcome { .. }) => {}
            Some(ServerMessage::Bye { reason }) => {
                return Err(Error::Handshake(format!(
                    "chat worker closed during handshake: {reason:?}"
                )));
            }
            _ => {
                return Err(Error::Handshake(
                    "chat worker closed before Welcome".to_owned(),
                ));
            }
        }

        let mut tracker = WorkerTracker::new(thread_id);
        let mut saw_snapshot = false;
        let deadline = Instant::now()
            + if wait_for_open {
                SESSION_OPEN_TIMEOUT
            } else {
                CHAT_WELCOME_TIMEOUT
            };

        let mut open_outcome = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break if saw_snapshot
                    && !matches!(tracker.run_state, RunState::Crashed | RunState::Exited)
                {
                    if wait_for_open && tracker.run_state == RunState::Resuming {
                        SessionOpenOutcome::Failed
                    } else {
                        SessionOpenOutcome::Opened
                    }
                } else {
                    SessionOpenOutcome::Failed
                };
            }
            reader.get_mut().set_timeout(Some(left))?;
            match read_frame::<_, ServerMessage>(&mut reader) {
                Ok(Some(ServerMessage::Snapshot { transcript, .. })) => {
                    let _ = tracker.apply_snapshot(&transcript);
                    saw_snapshot = true;
                    if !wait_for_open {
                        break outcome_for_state(tracker.run_state);
                    }
                    if let Some(outcome) = settled_open_outcome(tracker.run_state) {
                        break outcome;
                    }
                }
                Ok(Some(ServerMessage::Change { change, .. })) => {
                    let _ = tracker.apply_change(change);
                    if saw_snapshot
                        && wait_for_open
                        && let Some(outcome) = settled_open_outcome(tracker.run_state)
                    {
                        break outcome;
                    }
                }
                Ok(Some(ServerMessage::Bye { .. })) | Ok(None) => {
                    tracker.run_state = RunState::Exited;
                    break SessionOpenOutcome::Failed;
                }
                Ok(Some(_)) => {}
                Err(_) => {
                    break SessionOpenOutcome::Failed;
                }
            }
        };

        if wait_for_open
            && open_outcome == SessionOpenOutcome::Opened
            && let Some(expected) = expected_session_id
            && tracker.session_id.as_deref() != Some(expected)
        {
            open_outcome = SessionOpenOutcome::Failed;
        }

        set_read_timeout(reader.get_mut(), None)?;
        let initial_state = tracker.snapshot_update(None);

        let connection_id = NEXT_CHAT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed);
        let detached_cleanly = Arc::new(AtomicBool::new(false));
        let confirmed_session_id = Arc::new(Mutex::new(initial_state.session_id.clone()));
        let state_watch = Arc::new((Mutex::new(initial_state.run_state), Condvar::new()));
        let pending_acks: PendingAcks = Arc::new(Mutex::new(HashMap::new()));
        let handle = Arc::new(Self {
            connection_id,
            pid: attached.pid,
            writer: Mutex::new(writer),
            closer: closer.try_clone()?,
            detached_cleanly: Arc::clone(&detached_cleanly),
            confirmed_session_id: Arc::clone(&confirmed_session_id),
            state_watch: Arc::clone(&state_watch),
            pending_acks: Arc::clone(&pending_acks),
        });
        let observer = ChatObserver {
            thread_id,
            connection_id,
            reader,
            tracker,
            detached_cleanly,
            confirmed_session_id,
            state_watch,
            pending_acks,
        };

        Ok(HandshakenChat {
            handle,
            initial_state,
            open_outcome,
            observer,
        })
    }

    /// Returns the most recent session ID explicitly confirmed by this worker.
    pub(crate) fn confirmed_session_id(&self) -> Option<String> {
        self.confirmed_session_id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Waits up to `timeout` (stopping early on daemon shutdown) for a worker
    /// still in [`RunState::Resuming`] (`Status::Starting`) to settle to an
    /// opened or failed state.
    pub(crate) fn wait_until_settled(
        &self,
        timeout: Duration,
        shutdown: &ShutdownSignal,
    ) -> RunState {
        let deadline = Instant::now() + timeout;
        let (lock, cvar) = &*self.state_watch;
        let mut state = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while *state == RunState::Resuming {
            if shutdown.wait_timeout(Duration::ZERO) {
                break;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let slice = left.min(Duration::from_millis(100));
            let (next, _) = cvar
                .wait_timeout(state, slice)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
        *state
    }

    pub(crate) fn send_command(&self, command: Command) -> Result<CommandId> {
        let id = CommandId::random();
        let frame = ClientMessage::Command { command, id };
        let mut writer = self
            .writer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        write_frame(&mut *writer, &frame)?;
        Ok(id)
    }

    pub(crate) fn send_command_await_ack(&self, command: Command) -> Result<Option<Rejection>> {
        let id = CommandId::random();
        let (tx, rx) = bounded(1);
        self.pending_acks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, tx);
        let frame = ClientMessage::Command { command, id };
        let write_result = {
            let mut writer = self
                .writer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            write_frame(&mut *writer, &frame)
        };
        if let Err(err) = write_result {
            self.pending_acks
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&id);
            return Err(err.into());
        }
        match rx.recv_timeout(CHAT_WELCOME_TIMEOUT) {
            Ok(result) => result,
            Err(_) => {
                self.pending_acks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id);
                Err(Error::Handshake(
                    "timed out waiting for chat worker Ack".to_owned(),
                ))
            }
        }
    }

    pub(crate) fn send_prompt_await_ack(&self, text: String) -> Result<Option<Rejection>> {
        self.send_command_await_ack(Command::Prompt {
            text,
            attachments: Vec::new(),
            origin: None,
        })
    }

    /// Closes the daemon's observer socket while leaving the detached chat
    /// worker running undisturbed.
    pub(crate) fn detach_preserving_worker(&self) {
        self.detached_cleanly.store(true, Ordering::Release);
        self.closer.close();
    }
}

fn outcome_for_state(state: RunState) -> SessionOpenOutcome {
    match state {
        RunState::Crashed | RunState::Exited | RunState::Lost => SessionOpenOutcome::Failed,
        _ => SessionOpenOutcome::Opened,
    }
}

fn settled_open_outcome(state: RunState) -> Option<SessionOpenOutcome> {
    match state {
        RunState::Resuming => None,
        RunState::Crashed | RunState::Exited | RunState::Lost => Some(SessionOpenOutcome::Failed),
        _ => Some(SessionOpenOutcome::Opened),
    }
}

/// Builds a quoted handoff fallback context from the thread's on-disk journal
/// when native `--resume` fails or no native `session_id` is recorded.
pub(crate) fn build_handoff_fallback(
    thread_id: &ThreadId,
    agent: Agent,
    threads_dir: Option<&Path>,
) -> Option<String> {
    let dir = threads_dir
        .map(Path::to_path_buf)
        .or_else(chat_thread::threads_dir)?;
    let transcript_path = chat_thread::transcript_path(&dir, thread_id);
    let contents = chat_thread::file::Contents::read(&transcript_path).ok()?;
    let built = handoff::build(
        &contents.entries,
        handoff::Scope::Full {
            first_prompt: None,
            first_guest: None,
        },
        &[agent],
        handoff::BUDGET,
    )?;
    Some(built.text)
}

/// Tracks the minimal subset of a chat worker's [`Transcript`] needed by the daemon.
struct WorkerTracker {
    thread_id: ThreadId,
    session_id: Option<String>,
    run_state: RunState,
    last_tool: Option<String>,
    blocked_reason: Option<String>,
    queued_prompts: Vec<String>,
    title: Option<String>,
    permissions_count: usize,
    user_turns_seen: u64,
}

impl WorkerTracker {
    fn new(thread_id: ThreadId) -> Self {
        Self {
            thread_id,
            session_id: None,
            run_state: RunState::Idle,
            last_tool: None,
            blocked_reason: None,
            queued_prompts: Vec::new(),
            title: None,
            permissions_count: 0,
            user_turns_seen: 0,
        }
    }

    fn apply(&mut self, message: ServerMessage) -> Option<ChatStateUpdate> {
        match message {
            ServerMessage::Snapshot { transcript, .. } => Some(self.apply_snapshot(&transcript)),
            ServerMessage::Change { change, .. } => self.apply_change(change),
            ServerMessage::Welcome { .. }
            | ServerMessage::DeltaSnapshot(_)
            | ServerMessage::History { .. }
            | ServerMessage::Media { .. }
            | ServerMessage::RailTabSource { .. }
            | ServerMessage::Outline { .. }
            | ServerMessage::Ack { .. }
            | ServerMessage::Bye { .. } => None,
        }
    }

    fn apply_snapshot(&mut self, transcript: &Transcript) -> ChatStateUpdate {
        self.session_id = transcript.session.as_ref().map(|s| s.id.clone());
        self.title = transcript.session.as_ref().and_then(|s| s.title.clone());
        self.permissions_count = transcript.permissions.len();
        self.blocked_reason = transcript.permissions.first().map(|p| p.title.clone());
        self.queued_prompts = transcript.queued.iter().map(|q| q.text.clone()).collect();
        self.last_tool = transcript.entries.iter().rev().find_map(|entry| {
            if let EntryKind::Tool(tool) = &entry.kind {
                Some(tool.title.clone())
            } else {
                None
            }
        });
        self.user_turns_seen = transcript
            .entries
            .iter()
            .filter(|e| matches!(e.kind, EntryKind::User { .. }))
            .count() as u64;
        self.run_state = derive_run_state(&transcript.status, self.permissions_count > 0);
        self.snapshot_update(None)
    }

    fn apply_change(&mut self, change: Change) -> Option<ChatStateUpdate> {
        let mut new_user_turn_id = None;
        match change {
            Change::Status { status } => {
                self.run_state = derive_run_state(&status, self.permissions_count > 0);
            }
            Change::Session { session } => {
                if let Some(session) = session {
                    self.session_id = Some(session.id);
                    if session.title.is_some() {
                        self.title = session.title;
                    }
                }
            }
            Change::PermissionAsked { permission } => {
                self.permissions_count = self.permissions_count.saturating_add(1);
                self.blocked_reason = Some(permission.title);
                self.run_state = RunState::Blocked;
            }
            Change::PermissionResolved { .. } => {
                self.permissions_count = self.permissions_count.saturating_sub(1);
                if self.permissions_count == 0 {
                    self.blocked_reason = None;
                    if self.run_state == RunState::Blocked {
                        self.run_state = RunState::Working;
                    }
                }
            }
            Change::Push { entry } | Change::Replace { entry } => match entry.kind {
                EntryKind::Tool(tool) => {
                    if matches!(tool.status, ToolStatus::Pending | ToolStatus::InProgress)
                        || self.last_tool.is_none()
                    {
                        self.last_tool = Some(tool.title);
                    }
                }
                EntryKind::User { text, .. } => {
                    if !is_reboot_continue_prompt(&text) {
                        self.user_turns_seen = self.user_turns_seen.saturating_add(1);
                        new_user_turn_id = Some(format!("turn-{}", entry.id.0));
                    }
                }
                _ => return None,
            },
            Change::Queue { queued } => {
                self.queued_prompts = queued.into_iter().map(|q| q.text).collect();
            }
            _ => return None,
        }
        Some(self.snapshot_update(new_user_turn_id))
    }

    fn snapshot_update(&self, new_user_turn_id: Option<String>) -> ChatStateUpdate {
        ChatStateUpdate {
            thread_id: self.thread_id,
            session_id: self.session_id.clone(),
            run_state: self.run_state,
            last_tool: self.last_tool.clone(),
            blocked_reason: self.blocked_reason.clone(),
            queued_prompts: self.queued_prompts.clone(),
            title: self.title.clone(),
            has_user_activity: self.user_turns_seen > 0 || !self.queued_prompts.is_empty(),
            new_user_turn_id,
        }
    }
}

/// Queries the kernel-verified PID of the process listening on Unix socket `address`.
#[cfg(target_os = "linux")]
fn probe_socket_peer_pid(address: &Path) -> Option<u32> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
    let stream = std::os::unix::net::UnixStream::connect(address).ok()?;
    getsockopt(&stream, PeerCredentials)
        .ok()
        .and_then(|cred| u32::try_from(cred.pid()).ok())
        .filter(|pid| *pid > 0)
}

/// Queries the kernel-verified PID of the process listening on Unix socket `address`.
#[cfg(target_os = "macos")]
fn probe_socket_peer_pid(address: &Path) -> Option<u32> {
    use nix::sys::socket::{getsockopt, sockopt::LocalPeerPid};
    let stream = std::os::unix::net::UnixStream::connect(address).ok()?;
    getsockopt(&stream, LocalPeerPid)
        .ok()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe_socket_peer_pid(_address: &Path) -> Option<u32> {
    None
}

fn derive_run_state(status: &Status, blocked: bool) -> RunState {
    if blocked {
        return RunState::Blocked;
    }
    match status {
        Status::Starting => RunState::Resuming,
        Status::Idle => RunState::Idle,
        Status::Working => RunState::Working,
        Status::Failed { .. } => RunState::Crashed,
        Status::Exited { .. } => RunState::Exited,
    }
}

/// Marker prefix identifying daemon-generated reboot continuation prompts so
/// they do NOT reset the 1-per-turn loop breaker as if they were new user turns.
pub(crate) const REBOOT_CONTINUE_MARKER: &str = "[Sheprd RebootContinue]";

pub(crate) fn is_reboot_continue_prompt(text: &str) -> bool {
    text.trim_start().starts_with(REBOOT_CONTINUE_MARKER)
}
