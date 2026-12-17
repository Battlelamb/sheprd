//! Shared headless test fixtures for `sheprd-acp daemon` tests.

mod reboot;
mod recovery_queue;
mod restart;
mod rpc;
mod rpc_recovery;
mod service;

use std::{
    collections::HashMap,
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use sheprd_chat_protocol::{
    Command, EndpointId, Entry, EntryId, EntryKind, Permission, PermissionId, ServerMessage,
    SessionInfo, Status, Transcript, read_frame as read_chat_frame,
    write_frame as write_chat_frame,
};
use sheprd_client::private_endpoint::{Connection, Listener};
use sheprd_daemon::{
    boot::BootId,
    holder_protocol::{
        DaemonToHolder, HolderHello, HolderToDaemon, read_from_daemon, write_hello, write_to_daemon,
    },
    paths::DaemonPaths,
    protocol::TerminalId,
};

use super::{
    Error, Result,
    chat::{AttachedChat, ChatLauncher, SpawnChatSpec},
    pty::{AttachedHolder, PtyLauncher, SpawnPtySpec, probe_holder_socket},
    revival::RevivalConfig,
    server::{DaemonConfig, DaemonHandle},
    service::DaemonClient,
};

pub(super) struct FakeHolderState {
    pub alive: AtomicBool,
    pub connections_accepted: AtomicUsize,
    pub disconnect_on_next_input: AtomicBool,
    pub inputs: Mutex<Vec<Vec<u8>>>,
    pub resizes: Mutex<Vec<(u16, u16)>>,
    pub scrollback: Mutex<Vec<u8>>,
}

impl FakeHolderState {
    fn new(scrollback: Vec<u8>) -> Self {
        Self {
            alive: AtomicBool::new(true),
            connections_accepted: AtomicUsize::new(0),
            disconnect_on_next_input: AtomicBool::new(false),
            inputs: Mutex::new(Vec::new()),
            resizes: Mutex::new(Vec::new()),
            scrollback: Mutex::new(scrollback),
        }
    }
}

pub(super) struct FakePtyLauncher {
    next_pid: AtomicU32,
    pub spawns: Mutex<Vec<SpawnPtySpec>>,
    pub holders: Mutex<HashMap<TerminalId, Arc<FakeHolderState>>>,
    pub spawn_delay: Duration,
    pub immediate_exit_code: Mutex<Option<i32>>,
    active_spawns: AtomicUsize,
    pub peak_concurrent_spawns: AtomicUsize,
}

impl FakePtyLauncher {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            next_pid: AtomicU32::new(40_000),
            spawns: Mutex::new(Vec::new()),
            holders: Mutex::new(HashMap::new()),
            spawn_delay: Duration::ZERO,
            immediate_exit_code: Mutex::new(None),
            active_spawns: AtomicUsize::new(0),
            peak_concurrent_spawns: AtomicUsize::new(0),
        })
    }

    pub(super) fn with_spawn_delay(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            next_pid: AtomicU32::new(40_000),
            spawns: Mutex::new(Vec::new()),
            holders: Mutex::new(HashMap::new()),
            spawn_delay: delay,
            immediate_exit_code: Mutex::new(None),
            active_spawns: AtomicUsize::new(0),
            peak_concurrent_spawns: AtomicUsize::new(0),
        })
    }

    pub(super) fn spawn_count(&self) -> usize {
        self.spawns.lock().unwrap().len()
    }

    pub(super) fn holder_state(&self, id: &TerminalId) -> Option<Arc<FakeHolderState>> {
        self.holders.lock().unwrap().get(id).cloned()
    }
}

impl PtyLauncher for FakePtyLauncher {
    fn spawn(&self, spec: &SpawnPtySpec) -> Result<AttachedHolder> {
        let now_active = self.active_spawns.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self
            .peak_concurrent_spawns
            .fetch_max(now_active, Ordering::SeqCst);
        if !self.spawn_delay.is_zero() {
            thread::sleep(self.spawn_delay);
        }

        let pid = self.next_pid.fetch_add(1, Ordering::Relaxed);
        self.spawns.lock().unwrap().push(spec.clone());

        if spec.socket_path.exists() {
            let _ = std::fs::remove_file(&spec.socket_path);
        }
        let listener = Listener::bind(&spec.socket_path).map_err(|source| Error::Bind {
            path: spec.socket_path.clone(),
            source,
        })?;
        let state = Arc::new(FakeHolderState::new(
            format!("scrollback-for-{}", spec.terminal_id.as_str()).into_bytes(),
        ));
        self.holders
            .lock()
            .unwrap()
            .insert(spec.terminal_id.clone(), Arc::clone(&state));

        let hello = HolderHello {
            terminal_id: spec.terminal_id.clone(),
            boot_id: spec.boot_id.clone(),
            pid,
            cols: spec.cols,
            rows: spec.rows,
            cwd: spec.cwd.clone(),
            ring_seq: 0,
        };
        let sock = spec.socket_path.clone();
        let immediate_exit = *self.immediate_exit_code.lock().unwrap();
        let state_bg = Arc::clone(&state);
        thread::spawn(move || {
            while state_bg.alive.load(Ordering::Acquire) {
                let Ok(conn) = listener.accept() else {
                    break;
                };
                if !state_bg.alive.load(Ordering::Acquire) {
                    break;
                }
                state_bg.connections_accepted.fetch_add(1, Ordering::SeqCst);
                let hello = hello.clone();
                let st = Arc::clone(&state_bg);
                let sock_path = sock.clone();
                thread::spawn(move || {
                    let Ok((reader, writer, _closer)) = conn.split() else {
                        return;
                    };
                    let mut reader = BufReader::new(reader);
                    let mut writer = BufWriter::new(writer);
                    if write_hello(&mut writer, &hello).is_err() {
                        return;
                    }
                    if let Some(code) = immediate_exit {
                        let _ = write_to_daemon(
                            &mut writer,
                            &HolderToDaemon::Exited {
                                code: Some(code),
                                signal: None,
                            },
                        );
                        st.alive.store(false, Ordering::Release);
                        return;
                    }
                    while let Ok(Some(msg)) = read_from_daemon(&mut reader) {
                        match msg {
                            DaemonToHolder::Input { bytes } => {
                                if st.disconnect_on_next_input.swap(false, Ordering::SeqCst) {
                                    break;
                                }
                                st.inputs.lock().unwrap().push(bytes);
                            }
                            DaemonToHolder::Resize { cols, rows, .. } => {
                                st.resizes.lock().unwrap().push((cols, rows));
                            }
                            DaemonToHolder::ReadScrollback { max_bytes } => {
                                let buf = st.scrollback.lock().unwrap();
                                let start = buf.len().saturating_sub(max_bytes);
                                let _ = write_to_daemon(
                                    &mut writer,
                                    &HolderToDaemon::ScrollbackChunk {
                                        offset: start as u64,
                                        bytes: buf[start..].to_vec(),
                                        eof: true,
                                    },
                                );
                            }
                            DaemonToHolder::Signal { .. } => {}
                            DaemonToHolder::Shutdown { preserve_shell } => {
                                if !preserve_shell {
                                    st.alive.store(false, Ordering::Release);
                                    let _ = std::fs::remove_file(&sock_path);
                                    let _ =
                                        Connection::connect(&sock_path, Duration::from_millis(10));
                                }
                                break;
                            }
                        }
                    }
                });
            }
        });

        self.active_spawns.fetch_sub(1, Ordering::SeqCst);
        let conn = Connection::connect(&spec.socket_path, Duration::from_secs(2))?;
        AttachedHolder::from_connection(conn)
    }

    fn probe_and_attach(&self, socket_path: &Path) -> Result<Option<AttachedHolder>> {
        probe_holder_socket(socket_path)
    }
}

pub(super) struct FakeChatWorkerState {
    pub pid: u32,
    pub alive: AtomicBool,
    pub connections_accepted: AtomicUsize,
    pub received_prompts: Mutex<Vec<String>>,
    pub received_commands: Mutex<Vec<Command>>,
    pub status: Mutex<Status>,
    pub permissions: Mutex<Vec<Permission>>,
    pub entries: Mutex<Vec<Entry>>,
}

impl FakeChatWorkerState {
    fn new(pid: u32, status: Status) -> Self {
        Self {
            pid,
            alive: AtomicBool::new(true),
            connections_accepted: AtomicUsize::new(0),
            received_prompts: Mutex::new(Vec::new()),
            received_commands: Mutex::new(Vec::new()),
            status: Mutex::new(status),
            permissions: Mutex::new(Vec::new()),
            entries: Mutex::new(Vec::new()),
        }
    }
}

pub(super) struct FakeChatLauncher {
    endpoint_dir: PathBuf,
    next_pid: AtomicU32,
    pub spawns: Mutex<Vec<SpawnChatSpec>>,
    pub stop_calls: Mutex<Vec<Option<u32>>>,
    pub workers: Mutex<HashMap<EndpointId, Arc<FakeChatWorkerState>>>,
    pub fail_native_resume_once: AtomicBool,
    pub fail_post_welcome_resume_once: AtomicBool,
    pub initial_queued: Mutex<Vec<String>>,
    pub stay_starting_once: AtomicBool,
    pub reject_prompt_once: AtomicBool,
    pub queue_full_once_after_prompts: Mutex<Option<usize>>,
}

impl FakeChatLauncher {
    pub(super) fn new(endpoint_dir: PathBuf) -> Arc<Self> {
        std::fs::create_dir_all(&endpoint_dir).unwrap();
        Arc::new(Self {
            endpoint_dir,
            next_pid: AtomicU32::new(50_000),
            spawns: Mutex::new(Vec::new()),
            stop_calls: Mutex::new(Vec::new()),
            workers: Mutex::new(HashMap::new()),
            fail_native_resume_once: AtomicBool::new(false),
            fail_post_welcome_resume_once: AtomicBool::new(false),
            initial_queued: Mutex::new(Vec::new()),
            stay_starting_once: AtomicBool::new(false),
            reject_prompt_once: AtomicBool::new(false),
            queue_full_once_after_prompts: Mutex::new(None),
        })
    }

    pub(super) fn spawn_count(&self) -> usize {
        self.spawns.lock().unwrap().len()
    }

    pub(super) fn stop_call_count(&self) -> usize {
        self.stop_calls.lock().unwrap().len()
    }

    pub(super) fn worker_state(&self, id: &EndpointId) -> Option<Arc<FakeChatWorkerState>> {
        self.workers.lock().unwrap().get(id).cloned()
    }

    fn socket_path(&self, id: &EndpointId) -> PathBuf {
        sheprd_chat_protocol::endpoint_path(&self.endpoint_dir, id)
    }
}

impl ChatLauncher for FakeChatLauncher {
    fn spawn(&self, spec: &SpawnChatSpec) -> Result<AttachedChat> {
        self.spawns.lock().unwrap().push(spec.clone());
        if spec.resume_session_id.is_some()
            && self.fail_native_resume_once.swap(false, Ordering::AcqRel)
        {
            return Err(Error::ChatLaunch {
                source: std::io::Error::other("simulated native resume failure"),
            });
        }

        let pid = self.next_pid.fetch_add(1, Ordering::Relaxed);
        let sock = self.socket_path(&spec.endpoint_id);
        if sock.exists() {
            let _ = std::fs::remove_file(&sock);
        }
        let listener = Listener::bind(&sock).map_err(|source| Error::Bind {
            path: sock.clone(),
            source,
        })?;
        let fail_after_welcome = spec.resume_session_id.is_some()
            && self
                .fail_post_welcome_resume_once
                .swap(false, Ordering::AcqRel);
        let stay_starting = self.stay_starting_once.swap(false, Ordering::AcqRel);
        let reject_prompt = self.reject_prompt_once.swap(false, Ordering::AcqRel);
        let initial_status = if fail_after_welcome || stay_starting {
            Status::Starting
        } else {
            Status::Idle
        };
        let state = Arc::new(FakeChatWorkerState::new(pid, initial_status));
        self.workers
            .lock()
            .unwrap()
            .insert(spec.endpoint_id.clone(), Arc::clone(&state));

        let agent_name = spec.agent.display_name().to_owned();
        let session_id = spec
            .resume_session_id
            .clone()
            .unwrap_or_else(|| format!("sess-{}", spec.thread_id));
        let title = spec.title.clone();
        let initial_queued = self.initial_queued.lock().unwrap().clone();
        let mut queue_full_after = self.queue_full_once_after_prompts.lock().unwrap().take();
        let st_bg = Arc::clone(&state);
        thread::spawn(move || {
            while st_bg.alive.load(Ordering::Acquire) {
                let Ok(conn) = listener.accept() else {
                    break;
                };
                if !st_bg.alive.load(Ordering::Acquire) {
                    break;
                }
                st_bg.connections_accepted.fetch_add(1, Ordering::SeqCst);
                let agent_name = agent_name.clone();
                let session_id = session_id.clone();
                let title = title.clone();
                let initial_queued = initial_queued.clone();
                let mut queue_full_limit = queue_full_after.take();
                let st = Arc::clone(&st_bg);
                thread::spawn(move || {
                    let Ok((reader, writer, _closer)) = conn.split() else {
                        return;
                    };
                    let mut reader = BufReader::new(reader);
                    let mut writer = BufWriter::new(writer);
                    let Ok(Some(sheprd_chat_protocol::ClientMessage::Hello { .. })) =
                        read_chat_frame(&mut reader)
                    else {
                        return;
                    };
                    let _ = write_chat_frame(
                        &mut writer,
                        &ServerMessage::Welcome {
                            agent: agent_name.clone(),
                            pane: None,
                            version: sheprd_chat_protocol::VERSION,
                        },
                    );
                    let mut transcript = Transcript::new(agent_name);
                    transcript.status = st.status.lock().unwrap().clone();
                    transcript.permissions = st.permissions.lock().unwrap().clone();
                    transcript.queued = initial_queued
                        .iter()
                        .map(|text| sheprd_chat_protocol::Queued {
                            edit_token: None,
                            attachments: Vec::new(),
                            guest: None,
                            held: false,
                            id: sheprd_chat_protocol::CommandId::random(),
                            steered: false,
                            text: text.clone(),
                        })
                        .collect();
                    transcript.entries = st.entries.lock().unwrap().clone();
                    transcript.session = Some(SessionInfo {
                        restored_entries: std::collections::BTreeMap::new(),
                        can_steer: false,
                        continued: None,
                        cwd: None,
                        id: session_id,
                        title,
                    });
                    let cursor = sheprd_chat_protocol::Cursor::new_epoch();
                    let _ = write_chat_frame(
                        &mut writer,
                        &ServerMessage::Snapshot {
                            cursor,
                            transcript: Box::new(transcript),
                        },
                    );
                    if fail_after_welcome {
                        let _ = write_chat_frame(
                            &mut writer,
                            &ServerMessage::Change {
                                cursor: sheprd_chat_protocol::Cursor {
                                    epoch: cursor.epoch,
                                    seq: 1,
                                },
                                change: sheprd_chat_protocol::Change::Status {
                                    status: Status::Failed {
                                        message: "simulated session/load failure".to_owned(),
                                        restarts: false,
                                    },
                                },
                            },
                        );
                    }
                    let mut seq = 1u64;
                    while let Ok(Some(sheprd_chat_protocol::ClientMessage::Command {
                        command,
                        id,
                    })) = read_chat_frame(&mut reader)
                    {
                        let mut emit_idle_after_ack = false;
                        let rejected = if reject_prompt && matches!(command, Command::Prompt { .. })
                        {
                            Some(sheprd_chat_protocol::Rejection::EmptyPrompt)
                        } else if matches!(command, Command::Prompt { .. })
                            && queue_full_limit.is_some_and(|limit| {
                                st.received_prompts.lock().unwrap().len() >= limit
                            })
                        {
                            queue_full_limit = None;
                            emit_idle_after_ack = true;
                            Some(sheprd_chat_protocol::Rejection::QueueFull)
                        } else {
                            if let Command::Prompt { ref text, .. } = command {
                                st.received_prompts.lock().unwrap().push(text.clone());
                            }
                            st.received_commands.lock().unwrap().push(command);
                            None
                        };
                        let _ = write_chat_frame(&mut writer, &ServerMessage::Ack { id, rejected });
                        if emit_idle_after_ack {
                            seq += 1;
                            let _ = write_chat_frame(
                                &mut writer,
                                &ServerMessage::Change {
                                    cursor: sheprd_chat_protocol::Cursor {
                                        epoch: cursor.epoch,
                                        seq,
                                    },
                                    change: sheprd_chat_protocol::Change::Status {
                                        status: Status::Idle,
                                    },
                                },
                            );
                        }
                    }
                });
            }
        });

        let connection = Connection::connect(&sock, Duration::from_secs(2))?;
        Ok(AttachedChat {
            pid: Some(pid),
            connection,
        })
    }

    fn probe_and_attach(&self, endpoint_id: &EndpointId) -> Result<Option<AttachedChat>> {
        let sock = self.socket_path(endpoint_id);
        match Connection::connect(&sock, Duration::from_millis(200)) {
            Ok(connection) => {
                let pid = self.workers.lock().unwrap().get(endpoint_id).map(|w| w.pid);
                Ok(Some(AttachedChat { pid, connection }))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(Error::Io(error)),
        }
    }

    fn stop_worker(&self, pid: Option<u32>, endpoint_id: &EndpointId) {
        self.stop_calls.lock().unwrap().push(pid);
        if let Some(worker) = self.workers.lock().unwrap().get(endpoint_id) {
            worker.alive.store(false, Ordering::Release);
        }
        let sock = self.socket_path(endpoint_id);
        let _ = std::fs::remove_file(&sock);
    }
}

/// Creates a temporary directory with a short path under `/tmp` so Unix domain
/// socket paths (`.../ptys/<id>.sock`, `.../<endpoint>.sock`) stay well under
/// macOS's 104-byte `SUN_LEN` limit.
pub(super) fn short_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("sd")
        .tempdir_in("/tmp")
        .unwrap()
}

pub(super) fn start_test_daemon(
    paths: DaemonPaths,
    boot_id: &str,
    pty: Arc<FakePtyLauncher>,
    chat: Arc<FakeChatLauncher>,
    revival: RevivalConfig,
) -> DaemonHandle {
    let mut handle = DaemonHandle::start(DaemonConfig {
        paths,
        boot_id: BootId::new(boot_id).unwrap(),
        pty_launcher: pty,
        chat_launcher: chat,
        revival,
        in_process: true,
    })
    .unwrap();
    handle.wait_for_revival();
    handle
}

pub(super) fn fast_revival_config() -> RevivalConfig {
    RevivalConfig {
        auto_continue_on_reboot: true,
        max_concurrent_spawns: 6,
        network_max_wait: Duration::from_secs(2),
        network_initial_backoff: Duration::from_millis(5),
        network_max_backoff: Duration::from_millis(20),
        network_probe: Arc::new(|| true),
        threads_dir: None,
    }
}

pub(super) fn connect_client(paths: &DaemonPaths, after_seq: Option<u64>) -> DaemonClient {
    DaemonClient::connect(&paths.daemon_socket_path().unwrap(), after_seq)
        .unwrap()
        .1
}

#[allow(dead_code)]
pub(super) fn sample_user_entry(id: u64, text: &str) -> Entry {
    Entry {
        id: EntryId(id),
        kind: EntryKind::User {
            text: text.to_owned(),
            files: 0,
            guest: None,
            note: None,
        },
    }
}

#[allow(dead_code)]
pub(super) fn sample_permission(title: &str) -> Permission {
    Permission {
        call_id: None,
        id: PermissionId(1),
        title: title.to_owned(),
        options: Vec::new(),
        guest: None,
        question: None,
    }
}
