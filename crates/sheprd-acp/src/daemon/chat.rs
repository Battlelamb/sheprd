//! Detached chat worker supervision (`ChatLauncher`, `ChatWorkerHandle`).
//!
//! Each live chat runs in its own detached `sheprd-acp --headless` process
//! (separate process group/session), listening on its private `EndpointId`
//! socket. The daemon attaches as a lightweight `ClientKind::Cli` observer to
//! mirror `run_state`, `session_id`, `last_tool`, `blocked_reason`,
//! `queued_prompts`, and new user turns into SQLite and Stream 0 events.
//! Killing or upgrading `sheprd-acp daemon` only closes this observer socket;
//! the detached chat worker keeps running uninterrupted and reattaches on the
//! next daemon start.

use std::{
    io::{self, BufReader, BufWriter},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::Sender;
use sheprd_chat_protocol::{
    Agent, Change, ClientKind, ClientMessage, Command, CommandId, ENDPOINT_ENV, EndpointId,
    EntryKind, OptionValue, REVISION as CHAT_REVISION, ServerMessage, Status, ToolStatus,
    Transcript, VERSION as CHAT_VERSION, handoff, read_frame, thread as chat_thread, write_frame,
};
use sheprd_client::private_endpoint::{Closer, Connection, Writer};
use sheprd_daemon::protocol::{RunState, ThreadId};

use super::{
    Error, Result,
    pty::{is_endpoint_unavailable, is_pipe_busy, spawn_detached},
};

const CHAT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CHAT_WELCOME_TIMEOUT: Duration = Duration::from_secs(5);

/// Launch specification for a detached `sheprd-acp` chat worker.
#[derive(Clone, Debug)]
pub(crate) struct SpawnChatSpec {
    pub thread_id: ThreadId,
    pub endpoint_id: EndpointId,
    pub cwd: String,
    pub agent: Agent,
    pub adapter: u32,
    pub resume_session_id: Option<String>,
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub title: Option<String>,
}

/// Live connection to a detached chat worker's attach socket.
pub(crate) struct AttachedChat {
    pub pid: Option<u32>,
    pub connection: Connection,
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
    /// Populated when a new user prompt starts a fresh turn (resets reboot loop breaker).
    pub new_user_turn_id: Option<String>,
}

/// Events forwarded from a [`ChatWorkerHandle`] watcher thread to the daemon.
#[derive(Clone, Debug)]
pub(crate) enum ChatEvent {
    State(Box<ChatStateUpdate>),
    Disconnected {
        thread_id: ThreadId,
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
        if let Some(session_id) = &spec.resume_session_id {
            command.arg("--resume").arg(session_id);
        }
        // Always bind the worker to the daemon's chosen `ThreadId` so fresh,
        // resumed, and handoff-fallback chats write to the same transcript.
        command.arg("--thread").arg(spec.thread_id.to_string());
        command.arg(spec.agent.name());

        let child = spawn_detached(&mut command).map_err(|source| Error::ChatLaunch { source })?;
        let pid = child.id();

        let address = self
            .socket_path(&spec.endpoint_id)
            .ok_or_else(|| Error::ChatLaunch {
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "no private chat endpoint directory available",
                ),
            })?;
        let connection = wait_for_chat_socket(&address, CHAT_CONNECT_TIMEOUT)?;
        Ok(AttachedChat {
            pid: Some(pid),
            connection,
        })
    }

    fn probe_and_attach(&self, endpoint_id: &EndpointId) -> Result<Option<AttachedChat>> {
        let Some(address) = self.socket_path(endpoint_id) else {
            return Ok(None);
        };
        match Connection::connect(&address, Duration::from_millis(300)) {
            Ok(connection) => Ok(Some(AttachedChat {
                pid: None,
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
            let _ = super::lock::send_sigterm(pid);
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

/// Live observer + command handle attached to one detached chat worker.
pub(crate) struct ChatWorkerHandle {
    pub pid: Option<u32>,
    writer: Mutex<BufWriter<Writer>>,
    closer: Closer,
    detached_cleanly: Arc<AtomicBool>,
}

impl ChatWorkerHandle {
    /// Performs the `sheprd_chat_protocol` handshake and spawns the background
    /// observer thread updating the daemon with live state transitions.
    pub(crate) fn attach(
        thread_id: ThreadId,
        attached: AttachedChat,
        events: Sender<ChatEvent>,
    ) -> Result<Arc<Self>> {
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

        reader.set_timeout(Some(CHAT_WELCOME_TIMEOUT))?;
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
        reader.get_mut().set_timeout(None)?;

        let detached_cleanly = Arc::new(AtomicBool::new(false));
        let handle = Arc::new(Self {
            pid: attached.pid,
            writer: Mutex::new(writer),
            closer: closer.try_clone()?,
            detached_cleanly: Arc::clone(&detached_cleanly),
        });

        thread::Builder::new()
            .name(format!("daemon-chat-{}", thread_id))
            .spawn(move || {
                let mut tracker = WorkerTracker::new(thread_id);
                while let Ok(Some(message)) = read_frame::<_, ServerMessage>(&mut reader) {
                    if let Some(update) = tracker.apply(message) {
                        let _ = events.send(ChatEvent::State(Box::new(update)));
                    }
                }
                let _ = events.send(ChatEvent::Disconnected {
                    thread_id,
                    clean_detach: detached_cleanly.load(Ordering::Acquire),
                });
            })?;

        Ok(handle)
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

    pub(crate) fn send_prompt(&self, text: String) -> Result<CommandId> {
        self.send_command(Command::Prompt {
            text,
            attachments: Vec::new(),
            origin: None,
        })
    }

    pub(crate) fn apply_initial_settings(
        &self,
        auto_accept: bool,
        mode: Option<&str>,
        model: Option<&str>,
    ) {
        if auto_accept {
            let _ = self.send_command(Command::SetAutoAccept { on: true });
        }
        if let Some(mode) = mode {
            let _ = self.send_command(Command::SetMode {
                id: mode.to_owned(),
            });
        }
        if let Some(model) = model {
            let _ = self.send_command(Command::SetOption {
                id: "model".to_owned(),
                value: OptionValue::Choice {
                    id: model.to_owned(),
                },
            });
        }
    }

    /// Closes the daemon's observer socket while leaving the detached chat
    /// worker running undisturbed.
    pub(crate) fn detach_preserving_worker(&self) {
        self.detached_cleanly.store(true, Ordering::Release);
        self.closer.close();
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
            new_user_turn_id,
        }
    }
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
