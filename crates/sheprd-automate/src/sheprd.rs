//! Driving the native `sheprd-acp daemon` for hosts whose desktop runs its
//! terminals on `TerminalBackend::Sheprd`.
//!
//! Like `TmuxDrive`, agents run as native `sheprd-acp` chats inside daemon
//! terminals labelled with their automation run and chat endpoint so they can
//! be discovered, prompted, and sampled consistently.

use std::{collections::BTreeMap, path::Path};

use sheprd_backend::{AgentStatus, Backend, RunState, Spawn, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{ClientKind, ENDPOINT_ENV, EndpointId, TOKEN};
use sheprd_daemon::{
    client::{ConnectOptions, DaemonClient, SheprdBackend},
    paths::DaemonPaths,
};

use crate::herdr_core::{RUN_LABEL, SPACE_LABEL};

const SCROLLBACK: usize = 10_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Daemon(#[from] sheprd_daemon::Error),
    #[error(
        "sheprd daemon automations run agents as chats (mode = \"chat\") or drive herdr-core (terminals = \"herdr-core\")"
    )]
    TerminalAgent,
    #[error("sheprd daemon lists no Sheprd chat {0}; only chats can be prompted on sheprd")]
    NotChat(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// This host's native `sheprd-acp daemon`.
#[derive(Clone, Debug, Default)]
pub struct SheprdDrive;

impl SheprdDrive {
    pub fn new() -> Self {
        Self
    }

    fn connect(auto_start: bool) -> Result<DaemonClient> {
        Ok(DaemonClient::connect_default(ConnectOptions {
            client: ClientKind::Cli,
            auto_start,
            ..ConnectOptions::default()
        })?)
    }

    fn backend(auto_start: bool) -> Result<SheprdBackend> {
        Ok(SheprdBackend::new(Self::connect(auto_start)?, SCROLLBACK))
    }

    /// Starts a native `sheprd-acp` chat for `harness` in `checkout`, labelled
    /// with its run and chat endpoint. Answers its daemon terminal ID.
    #[allow(clippy::too_many_arguments)]
    pub fn start_chat_in_dir(
        &self,
        checkout: &Path,
        harness: &str,
        agent_args: &[String],
        label: &str,
        space: Option<&str>,
        acp_program: &Path,
        endpoint: &EndpointId,
    ) -> Result<String> {
        let mut labels = BTreeMap::from([
            (RUN_LABEL.to_owned(), label.to_owned()),
            (TOKEN.to_owned(), endpoint.to_string()),
        ]);
        if let Some(space) = space.filter(|space| !space.is_empty()) {
            labels.insert(SPACE_LABEL.to_owned(), space.to_owned());
        }
        let spawn = Spawn {
            argv: crate::chat::argv(acp_program, harness, agent_args),
            cwd: Some(checkout.to_path_buf()),
            env: vec![(ENDPOINT_ENV.to_owned(), endpoint.to_string())],
            labels,
            name: None,
        };
        let backend = Self::backend(true)?;
        Ok(backend.spawn(&spawn)?.id.to_string())
    }

    /// Lists terminals from the daemon (auto-starting when called by active work).
    pub fn terminals(&self) -> Result<Vec<TerminalInfo>> {
        let backend = Self::backend(true)?;
        Ok(backend.terminals()?)
    }

    /// Lists terminals from an already-running daemon without auto-starting it.
    pub fn running_terminals() -> Option<Vec<TerminalInfo>> {
        let socket = DaemonPaths::discover().ok()?.daemon_socket_path().ok()?;
        if !socket.exists() {
            return None;
        }
        Self::backend(false).ok()?.terminals().ok()
    }

    /// Holder PID for `terminal` when the daemon is running.
    pub fn root_pid(&self, terminal: &str) -> Option<u32> {
        let id = TerminalId::new(terminal)
            .ok()
            .filter(TerminalId::is_sheprd)?;
        let client = Self::connect(false).ok()?;
        let state = client.list_state().ok()?;
        state
            .terminals
            .into_iter()
            .find(|rec| rec.id == id && !rec.closed)
            .and_then(|rec| rec.holder_pid)
    }
}

pub fn endpoint(terminal: &TerminalInfo) -> Option<EndpointId> {
    terminal.labels.get(TOKEN)?.parse().ok()
}

pub fn agent(terminal: &TerminalInfo) -> Option<String> {
    sheprd_core_client::agent_name(terminal)
}

pub fn live(terminal: &TerminalInfo) -> bool {
    terminal.state == RunState::Running
}

pub fn quiet(terminal: &TerminalInfo) -> bool {
    matches!(terminal.agent, AgentStatus::Idle | AgentStatus::Done)
}
