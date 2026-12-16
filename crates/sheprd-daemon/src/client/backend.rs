//! `sheprd-acp daemon` as a `sheprd_backend::{Backend, WatchBackend}`.

use std::{path::PathBuf, time::Duration};

use sheprd_backend::{
    AgentStatus, Change, Exit, Role, RunState as BackendRunState, Size, Spawn, TerminalId,
    TerminalInfo,
};
use sheprd_session::{
    WORKSPACE_LABEL,
    spaces::{Edit, Spaces},
};

use crate::{
    Error, Result,
    client::{
        daemon_client::{
            CreateChatRequest, DaemonClient, DaemonSubscription, SpawnTerminalRequest,
            SubscriptionBatch,
        },
        terminal::SheprdTerminal,
    },
    protocol::{BootPolicy, ChatRecord, EventKind, RunState, TerminalRecord},
};

const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 24;

/// Native Sheprd session daemon backend implementing
/// `sheprd_backend::{Backend, WatchBackend}` plus shared `Spaces` and chat RPCs.
#[derive(Clone)]
pub struct SheprdBackend {
    client: DaemonClient,
    /// Scrollback lines each attached terminal keeps in its client emulator.
    scrollback: usize,
}

impl SheprdBackend {
    pub fn new(client: DaemonClient, scrollback: usize) -> Self {
        Self { client, scrollback }
    }

    pub fn client(&self) -> &DaemonClient {
        &self.client
    }

    pub fn set_scrollback(&mut self, scrollback: usize) {
        self.scrollback = scrollback;
    }

    pub fn scrollback(&self) -> usize {
        self.scrollback
    }

    /// Reads the daemon's shared workspace/tab layout document and its version.
    pub fn spaces_get(&self) -> Result<(Spaces, u64)> {
        self.client.spaces_get()
    }

    /// Applies `edits` atomically to the daemon's shared workspace/tab layout.
    pub fn spaces_edit(&self, edits: &[Edit]) -> Result<(Spaces, u64)> {
        self.client.spaces_edit(edits)
    }

    /// Lists all active daemon-managed chats.
    pub fn list_chats(&self) -> Result<Vec<ChatRecord>> {
        Ok(self.client.list_state()?.chats)
    }

    /// Starts a durable daemon-managed chat.
    pub fn create_chat(&self, req: CreateChatRequest) -> Result<ChatRecord> {
        self.client.create_chat(req)
    }
}

impl sheprd_backend::Backend for SheprdBackend {
    type Error = Error;
    type Terminal = SheprdTerminal;

    fn terminals(&self) -> Result<Vec<TerminalInfo>> {
        let state = self.client.list_state()?;
        Ok(state
            .terminals
            .iter()
            .filter(|rec| !rec.closed)
            .map(record_to_terminal_info)
            .collect())
    }

    fn attach(&self, id: &TerminalId, size: Size, role: Role) -> Result<SheprdTerminal> {
        SheprdTerminal::attach(&self.client, id, size, role, self.scrollback)
    }

    fn spawn(&self, spawn: &Spawn) -> Result<TerminalInfo> {
        let cwd = spawn
            .cwd
            .as_deref()
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|cwd| !cwd.trim().is_empty())
            .unwrap_or_else(fallback_cwd);
        let workspace_id = spawn.labels.get(WORKSPACE_LABEL).cloned();
        let record = self.client.spawn_terminal(SpawnTerminalRequest {
            workspace_id,
            cwd,
            argv: spawn.argv.clone(),
            env: spawn.env.clone(),
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            boot_policy: BootPolicy::Shell,
            label: spawn.name.clone(),
            labels: spawn.labels.clone(),
        })?;
        Ok(record_to_terminal_info(&record))
    }

    fn kill(&self, id: &TerminalId) -> Result<()> {
        self.client.kill_terminal(id)
    }
}

impl sheprd_backend::WatchBackend for SheprdBackend {
    type Changes = SheprdChanges;

    fn watch(&self) -> Result<(Vec<TerminalInfo>, SheprdChanges)> {
        let (snapshot, subscription) = self.client.subscribe()?;
        let terminals = snapshot
            .terminals
            .iter()
            .filter(|rec| !rec.closed)
            .map(record_to_terminal_info)
            .collect();
        Ok((
            terminals,
            SheprdChanges {
                client: self.client.clone(),
                subscription,
            },
        ))
    }
}

/// Ordered stream of terminal inventory changes from `sheprd-acp daemon`.
pub struct SheprdChanges {
    client: DaemonClient,
    subscription: DaemonSubscription,
}

impl sheprd_backend::Changes for SheprdChanges {
    type Error = Error;

    fn next(&mut self, timeout: Duration) -> Result<Vec<Change>> {
        match self.subscription.next_batch(timeout)? {
            SubscriptionBatch::Missed => {
                let snapshot = self.client.list_state()?;
                self.subscription.reset_seq(snapshot.seq);
                let terminals = snapshot
                    .terminals
                    .iter()
                    .filter(|rec| !rec.closed)
                    .map(record_to_terminal_info)
                    .collect();
                Ok(vec![Change::Resync(terminals)])
            }
            SubscriptionBatch::Events(events) => {
                let mut changes = Vec::new();
                for event in events {
                    match event.kind {
                        EventKind::TerminalUpserted(record) => {
                            if record.closed {
                                changes.push(Change::Removed(record.id));
                            } else {
                                changes.push(Change::Upsert(record_to_terminal_info(&record)));
                            }
                        }
                        EventKind::TerminalRemoved { id } => {
                            changes.push(Change::Removed(id));
                        }
                        EventKind::SpacesUpdated { .. }
                        | EventKind::ChatUpserted(_)
                        | EventKind::ChatRemoved { .. }
                        | EventKind::RevivalProgress { .. } => {}
                    }
                }
                Ok(changes)
            }
        }
    }
}

/// Converts a daemon [`TerminalRecord`] into a [`TerminalInfo`].
pub fn record_to_terminal_info(record: &TerminalRecord) -> TerminalInfo {
    let mut labels = record.labels.clone();
    if let Some(workspace_id) = &record.workspace_id {
        labels.insert(WORKSPACE_LABEL.to_owned(), workspace_id.clone());
    }
    let cwd = (!record.cwd.trim().is_empty()).then(|| PathBuf::from(&record.cwd));
    let state = match record.run_state {
        RunState::Exited => BackendRunState::Exited(Exit {
            code: record.exit_code,
        }),
        RunState::Lost | RunState::Crashed => BackendRunState::Lost,
        RunState::Idle
        | RunState::Running
        | RunState::Working
        | RunState::Blocked
        | RunState::Resuming => BackendRunState::Running,
    };
    let agent = match record.run_state {
        RunState::Working | RunState::Resuming => AgentStatus::Working,
        RunState::Blocked => AgentStatus::Blocked,
        RunState::Idle => AgentStatus::Idle,
        RunState::Running | RunState::Exited | RunState::Crashed | RunState::Lost => {
            AgentStatus::Unknown
        }
    };
    TerminalInfo {
        agent,
        cwd,
        foreground: record.foreground.clone(),
        id: record.id.clone(),
        labels,
        name: record.label.clone(),
        reporter: record.reporter.clone(),
        state,
        title: record.title.clone().filter(|title| !title.is_empty()),
    }
}

/// Converts a daemon chat [`RunState`] into [`AgentStatus`].
pub fn chat_run_state_to_agent_status(state: RunState) -> AgentStatus {
    match state {
        RunState::Working | RunState::Resuming => AgentStatus::Working,
        RunState::Blocked => AgentStatus::Blocked,
        RunState::Idle => AgentStatus::Idle,
        RunState::Running => AgentStatus::Working,
        RunState::Exited => AgentStatus::Done,
        RunState::Crashed | RunState::Lost => AgentStatus::Unknown,
    }
}

fn fallback_cwd() -> String {
    std::env::current_dir()
        .ok()
        .or_else(std::env::home_dir)
        .map(|path| path.to_string_lossy().into_owned())
        .filter(|path| !path.trim().is_empty())
        .unwrap_or_else(|| ".".to_owned())
}
