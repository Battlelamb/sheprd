//! The record Sheprd continues this chat from once Herdr restores its pane
//! after a reboot or a server restart (`sheprd_chat_protocol::restore`).
//!
//! It is written when the agent's session opens and removed when this
//! program ends on its own. A chat that is killed, as a reboot kills it,
//! leaves its record behind; that is the point.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use sheprd_chat_protocol::{Agent, EndpointId, PiProgram, restore, thread::ThreadId};

use crate::{cli::AgentChoice, herdr::Target};

pub(crate) mod core;
#[cfg(feature = "tmux")]
mod tmux;

pub(crate) trait Continuity: Send {
    fn agent_started(&self, _pid: u32) -> anyhow::Result<()> {
        Ok(())
    }
    fn switched(&mut self, agent: Agent);
    fn agent_switched(&mut self, _pid: u32) {}
    fn hold_for_switch(&self) -> crate::Result<()>;
    fn opened(&self, session: &str);
    fn ended(&self);
}

/// Shares a [`Continuity`] keeper across the session loop, shutdown, and
/// delayed attach-socket binding so recovery state can be re-persisted once
/// disk space returns without racing switches or clean exit.
#[derive(Clone)]
pub(crate) struct SharedKeeper(Arc<Mutex<SharedKeeperState>>);

struct SharedKeeperState {
    ended: bool,
    keeper: Box<dyn Continuity>,
    pid: Option<u32>,
    session: Option<String>,
}

impl SharedKeeper {
    pub(crate) fn new(keeper: Box<dyn Continuity>, pid: u32) -> Self {
        Self(Arc::new(Mutex::new(SharedKeeperState {
            ended: false,
            keeper,
            pid: Some(pid),
            session: None,
        })))
    }

    pub(crate) fn agent_started(&self) -> anyhow::Result<()> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(pid) = state.pid else {
            return Ok(());
        };
        state.keeper.agent_started(pid)
    }

    pub(crate) fn switched(&self, agent: Agent) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.session = None;
        state.keeper.switched(agent);
    }

    pub(crate) fn agent_switched(&self, pid: u32) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.pid = Some(pid);
        state.keeper.agent_switched(pid);
    }

    pub(crate) fn opened(&self, session: &str) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.session = Some(session.to_owned());
        state.keeper.opened(session);
    }

    pub(crate) fn hold_for_switch(&self) -> crate::Result<()> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // The current agent is about to stop (for either a switch or a
        // same-agent restart); never let a delayed bind repersist its pid or
        // old session and undo the hold before the replacement opens.
        state.pid = None;
        state.session = None;
        state.keeper.hold_for_switch()
    }

    /// Re-writes the current child and session recovery state once a delayed
    /// bind succeeds after startup failed with a full disk.
    pub(crate) fn repersist(&self) {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.ended {
            return;
        }
        if let Some(pid) = state.pid {
            let _ = state.keeper.agent_started(pid);
        }
        if let Some(session) = state.session.as_deref() {
            state.keeper.opened(session);
        }
    }

    pub(crate) fn ended(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.ended = true;
        state.pid = None;
        state.session = None;
        state.keeper.ended();
    }
}

pub(crate) fn keeper(
    target: Option<&Target>,
    endpoint: Option<&EndpointId>,
    agent: &AgentChoice,
    adapter: bool,
    cwd: &Path,
    pid: u32,
    thread: Option<ThreadId>,
) -> Option<Box<dyn Continuity>> {
    let dir = restore::restore_dir();
    #[cfg(feature = "tmux")]
    if let Some(keeper) = tmux::Keeper::new(endpoint, agent, adapter, cwd) {
        return Some(Box::new(keeper));
    }
    let mut keeper = if target.is_none() && std::env::var_os("HC_TERMINAL_ID").is_some() {
        Keeper::core(dir, endpoint, agent, adapter, cwd, |name| {
            std::env::var_os(name)
        })
    } else {
        Keeper::new(dir, target, endpoint, agent, adapter, cwd)
    }?
    .with_thread(thread);
    keeper.child = Some(pid);
    Some(Box::new(keeper))
}

/// Held for the life of a chat that a tmux pane could reopen, before its
/// agent starts: refuses while the pane's previous chat or agent runs.
pub(crate) fn tmux_guard(options: &crate::cli::Options) -> anyhow::Result<Option<std::fs::File>> {
    #[cfg(feature = "tmux")]
    return tmux::guard(&options.agent, options.attach);
    #[cfg(not(feature = "tmux"))]
    {
        let _ = options;
        Ok(None)
    }
}

/// A detached view or a failed agent is not a request to forget continuity.
pub(crate) fn expected_end(input: &crate::session::Input) -> bool {
    matches!(
        input,
        crate::session::Input::Shutdown | crate::session::Input::AgentExited { code: Some(0), .. }
    )
}

/// One chat's record, waiting for the agent's session id.
#[derive(Clone, Debug)]
pub(crate) struct Keeper {
    adapter: bool,
    agent: Agent,
    args: Vec<String>,
    pub(super) child: Option<u32>,
    core: bool,
    cwd: PathBuf,
    dir: PathBuf,
    endpoint: EndpointId,
    pane: String,
    socket: PathBuf,
    /// The thread the chat keeps, which a restore continues.
    pub(super) thread: Option<ThreadId>,
}

impl Keeper {
    /// A core terminal has its own identity, even when its daemon inherited
    /// Herdr 1's environment. Keep these records away from the Herdr 1 scanner:
    /// a core address must never be interpreted as a Herdr pane.
    pub(crate) fn core(
        dir: Option<PathBuf>,
        endpoint: Option<&EndpointId>,
        agent: &AgentChoice,
        adapter: bool,
        cwd: &Path,
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Option<Self> {
        let pane = var("HC_TERMINAL_ID")?.into_string().ok()?;
        let socket = PathBuf::from(var("HC_TERMINAL_SOCKET")?);
        // These are the identity variables core injects into the terminal,
        // not HC_SOCKET, which can name the caller's unrelated core.
        if pane.is_empty() || pane.contains('/') || !socket.is_absolute() {
            return None;
        }
        let target = Target { pane, socket };
        let AgentChoice::Builtin { agent, args } = agent else {
            return None;
        };
        let args = args
            .iter()
            .map(|arg| arg.to_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let mut keeper = Self::new(
            dir.map(|dir| dir.join("core")),
            Some(&target),
            endpoint,
            &AgentChoice::Builtin {
                agent: *agent,
                args: Vec::new(),
            },
            adapter,
            cwd,
        )?;
        keeper.args = args;
        keeper.core = true;
        Some(keeper)
    }

    /// A keeper for a chat a client could continue: a built-in agent, in a
    /// Herdr pane, listening for clients. A custom command, a chat outside
    /// Herdr, or one that does not listen keeps nothing.
    pub(crate) fn new(
        dir: Option<PathBuf>,
        target: Option<&Target>,
        endpoint: Option<&EndpointId>,
        agent: &AgentChoice,
        adapter: bool,
        cwd: &Path,
    ) -> Option<Self> {
        let AgentChoice::Builtin { agent, args } = agent else {
            return None;
        };
        // Extra agent arguments are not kept, so a chat started with them
        // could not be continued as it was.
        if !args.is_empty() {
            return None;
        }
        let target = target?;
        Some(Self {
            adapter,
            agent: *agent,
            args: Vec::new(),
            child: None,
            core: false,
            cwd: cwd.to_owned(),
            dir: dir?,
            endpoint: endpoint?.clone(),
            pane: target.pane.clone(),
            socket: target.socket.clone(),
            thread: None,
        })
    }

    /// The keeper of a chat that keeps thread `thread`.
    pub(crate) fn with_thread(mut self, thread: Option<ThreadId>) -> Self {
        self.thread = thread;
        self
    }

    /// The record of the chat whose agent session is `session`.
    fn record(&self, session: &str) -> restore::Record {
        restore::Record {
            adapter: self.adapter,
            agent: self.agent,
            cwd: self.cwd.clone(),
            endpoint: self.endpoint.clone(),
            pane: self.pane.clone(),
            session: session.to_owned(),
            socket: self.socket.clone(),
            thread: self.thread,
            pi_program: self.pi_program(),
        }
    }

    /// The pi-family program this chat runs with, recorded so a restore
    /// continues its session with the program the session belongs to. Only
    /// a Pi chat records one, and only when its environment names a known
    /// program.
    fn pi_program(&self) -> Option<PiProgram> {
        if self.agent != Agent::Pi {
            return None;
        }
        crate::pi::selection_from(std::env::var_os(sheprd_chat_protocol::PI_PROGRAM_ENV).as_deref())
    }
}

impl Continuity for Keeper {
    fn agent_started(&self, pid: u32) -> anyhow::Result<()> {
        if self.core {
            core::agent_started(&self.dir, &self.endpoint, pid)?;
        }
        Ok(())
    }

    /// The chat switched to `agent`; the session
    /// that opens next is that agent's. The record of the agent before goes
    /// at once: should the new one fail to start, a restore must not bring
    /// back the agent the user switched away from.
    fn switched(&mut self, agent: Agent) {
        restore::remove(&self.dir, &self.endpoint);
        self.agent = agent;
        self.args.clear();
    }

    /// Holds a core chat's automatic recovery before a switch stops the
    /// agent its record names, so a chat program lost mid-switch is never
    /// relaunched with that agent and its session beside the new one. A
    /// switch that cannot hold it must start no other agent.
    fn hold_for_switch(&self) -> crate::Result<()> {
        if !self.core {
            return Ok(());
        }
        core::switching(self).map_err(crate::Error::RecoveryHold)
    }

    /// The agent a switch asked for started as `pid`. A core chat records it
    /// as the agent a later restore must find gone; when that cannot be
    /// written, the earlier agent's record goes too, so a restore refuses
    /// rather than take the switched-away agent's end for this one's.
    fn agent_switched(&mut self, pid: u32) {
        self.child = Some(pid);
        if self.core && self.agent_started(pid).is_err() {
            core::agent_ended(&self.dir, &self.endpoint);
        }
    }

    /// Records the session that just opened, replacing an earlier one. A
    /// session id that could not be typed back safely is not kept, and its
    /// earlier record goes with it, so a restore never continues a session
    /// other than the chat's last.
    fn opened(&self, session: &str) {
        if !self.args.is_empty() || self.record(session).write(&self.dir).is_err() {
            restore::remove(&self.dir, &self.endpoint);
        }
        if self.core
            && let Err(error) = core::opened(self, session)
        {
            eprintln!("sheprd-acp: could not persist automatic chat recovery: {error:#}");
        }
    }

    /// Removes the record: the chat ended on its own.
    fn ended(&self) {
        if self.core
            && let Err(error) = core::closed(self)
        {
            eprintln!("sheprd-acp: could not persist the chat closure: {error:#}");
        }
        restore::remove(&self.dir, &self.endpoint);
        core::agent_ended(&self.dir, &self.endpoint);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
