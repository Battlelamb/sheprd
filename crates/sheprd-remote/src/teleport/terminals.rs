//! The terminals the app keeps tabs for, whichever backend runs them: Herdr 2
//! (herdr-core) or tmux, told apart by their terminal IDs as the app tells
//! them apart. A move reads, prompts, starts, types into, and ends them
//! through the backend that owns each.

use super::{
    core::{self, Discovered, Terminal},
    error::{Error, Result, Step},
    host::Host,
    tmux,
};
use sheprd_backend::{TerminalBackend, TerminalId};
use sheprd_session::panes::Panes;
use std::{collections::HashMap, sync::atomic::AtomicBool, time::Duration};

/// The backend that runs the terminal `id`: tmux for a Sheprd tmux
/// session's ID, herdr-core for any other.
pub(super) fn backend(id: &str) -> TerminalBackend {
    TerminalId::new(id)
        .map(|id| TerminalBackend::owner(&id))
        .unwrap_or(TerminalBackend::Core)
}

/// The backend that runs a tab the app keeps, by its first terminal.
pub(super) fn tab_backend(panes: &Panes) -> TerminalBackend {
    panes
        .terminals()
        .first()
        .map_or(TerminalBackend::Core, |id| TerminalBackend::owner(id))
}

/// Each of `ids` as its backend reports it, and the agent sessions found in
/// them. A terminal its backend no longer knows is left out.
pub(super) fn read(
    host: &Host,
    ids: &[String],
    cancelled: &AtomicBool,
) -> Result<(HashMap<String, Terminal>, Discovered)> {
    let (in_tmux, in_core): (Vec<String>, Vec<String>) = ids
        .iter()
        .cloned()
        .partition(|id| backend(id) == TerminalBackend::Tmux);
    let mut terminals = core::terminals(host, &in_core, cancelled)?;
    let mut found = core::sessions(host, &terminals, cancelled)?;
    let mut tmux_terminals = tmux::terminals(host, &in_tmux, cancelled)?;
    let tmux_found = tmux::sessions(host, &mut tmux_terminals, cancelled)?;
    terminals.extend(tmux_terminals);
    found.sessions.extend(tmux_found.sessions);
    found.bindings.extend(tmux_found.bindings);
    Ok((terminals, found))
}

/// Ask the agent in `terminal` for a handoff note at `note` and wait for it.
pub(super) fn prompt(
    host: &Host,
    terminal: &str,
    prompt: &str,
    note: &str,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<()> {
    match backend(terminal) {
        TerminalBackend::Tmux => tmux::prompt(host, terminal, prompt, note, timeout, cancelled),
        _ => core::prompt(host, terminal, prompt, timeout, cancelled),
    }
}

/// Whether `host` can run terminals in `backend`. Herdr 1 is taken to be
/// there: its workspace is what the move lands in.
pub(super) fn available(
    host: &Host,
    backend: TerminalBackend,
    cancelled: &AtomicBool,
) -> Result<bool> {
    match backend {
        TerminalBackend::Herdr => Ok(true),
        TerminalBackend::Core => core::available(host, cancelled),
        TerminalBackend::Tmux => tmux::available(host, cancelled),
        TerminalBackend::Sheprd => Ok(false),
    }
}

/// Starts an idle shell in `backend` on `host`, in `cwd`, and returns its
/// terminal ID.
pub(super) fn start_shell(host: &Host, backend: TerminalBackend, cwd: &str) -> Result<String> {
    match backend {
        TerminalBackend::Tmux => tmux::start_shell(host, cwd),
        _ => core::start_shell(host, cwd, &AtomicBool::new(false)),
    }
}

/// Types `line` into `terminal` and presses Enter.
pub(super) fn type_line(
    host: &Host,
    terminal: &str,
    line: &str,
    cancelled: &AtomicBool,
) -> Result<()> {
    if cancelled.load(std::sync::atomic::Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    match backend(terminal) {
        TerminalBackend::Tmux => tmux::type_line(host, terminal, line, Step::Launch),
        _ => core::type_line(host, terminal, line, cancelled),
    }
}

/// Ends the programs of `terminals`. Their tabs belong to the app, which
/// closes them; a terminal already gone counts as ended.
pub(super) fn stop(host: &Host, terminals: &[String], cancelled: &AtomicBool) -> Result<()> {
    let (in_tmux, in_core): (Vec<String>, Vec<String>) = terminals
        .iter()
        .cloned()
        .partition(|id| backend(id) == TerminalBackend::Tmux);
    // Both are tried, so one backend failing still ends the other's.
    let core = core::stop(host, &in_core, cancelled);
    let tmux = tmux::stop(host, &in_tmux);
    core.and(tmux)
}

/// Terminals started on a destination for a move that has not finished:
/// dropped before [`Spawned::keep`], it ends them, since no tab would ever
/// show them, and closes the Herdr 1 tabs it made.
pub(super) struct Spawned<'a> {
    host: &'a Host,
    ids: Vec<String>,
    tabs: Vec<String>,
}

impl<'a> Spawned<'a> {
    pub(super) fn new(host: &'a Host) -> Self {
        Self {
            host,
            ids: Vec::new(),
            tabs: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, id: String) {
        self.ids.push(id);
    }

    pub(super) fn push_tab(&mut self, id: String) {
        self.tabs.push(id);
    }

    /// The move finished: the app opens their tabs.
    pub(super) fn keep(mut self) {
        self.ids.clear();
        self.tabs.clear();
    }
}

impl Drop for Spawned<'_> {
    fn drop(&mut self) {
        // Even a cancelled move ends what it started.
        if !self.ids.is_empty()
            && let Err(error) = stop(self.host, &self.ids, &AtomicBool::new(false))
        {
            tracing::warn!(%error, "Could not end the terminals of a failed teleport");
        }
        for tab in &self.tabs {
            if let Err(error) =
                self.host
                    .herdr_ok(Step::Tabs, &["tab", "close", tab], &AtomicBool::new(false))
            {
                tracing::warn!(%error, %tab, "Could not close a destination tab of a failed teleport");
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
