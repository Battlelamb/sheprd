//! Measuring the agents automations started, once a minute: tokens from
//! their session files, CPU and memory from their panes' processes. An
//! agent counts as done, and stops counting toward the host's agent cap,
//! when its pane closes, its shell is back at the prompt, Herdr has called
//! it idle or done for ten minutes, or a day has passed. On herdr-core, its
//! terminal gone or finished is its pane closed. A read that fails for any
//! other reason, such as Herdr not answering, proves nothing: the agent
//! keeps counting and is read again next time.

use crate::{
    drive::Drive,
    herdr::{self, Herdr},
    herdr_core::HerdrCore,
    logbook::Logbook,
    paths::Paths,
    process::Meter,
    runner::{now, start_of_day},
    sheprd::SheprdDrive,
    store::{AgentRow, Store},
    tmux::TmuxDrive,
    usage,
};
use sheprd_automation::report::Terminals;
use sheprd_backend::TerminalInfo;
use sheprd_core_client::wire::{StatusState, Terminal, TerminalState};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

pub const INTERVAL: Duration = Duration::from_secs(60);
const IDLE_DONE: i64 = 600;
const AT_MOST: i64 = 86_400;

/// Samples until `stop` is set; checks it every second. `drives` holds every
/// drive the daemon has driven since it started, the current one last, so
/// agents started before a change of backend are still seen to end.
pub fn run(paths: &Paths, drives: &Mutex<Vec<Drive>>, log: &Logbook, stop: &Arc<AtomicBool>) {
    let mut sampler = Sampler::default();
    let home = usage::home_dir();
    loop {
        let current = drives
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match Store::open(&paths.database()) {
            Ok(store) => {
                if let Err(error) = sampler.sample(&store, &current, &home) {
                    log.warn(format!("sampling agents: {error}"));
                }
            }
            Err(error) => log.warn(format!("sampling agents: {error}")),
        }
        for _ in 0..INTERVAL.as_secs() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}

#[derive(Default)]
struct Sampler {
    meters: HashMap<(i64, u32), Meter>,
    idle_since: HashMap<(i64, u32), i64>,
}

/// What one look at an agent's pane found.
#[derive(Default)]
struct Look {
    /// Its pane closed, or its program ended.
    gone: bool,
    /// Its agent said it is idle or done.
    quiet: bool,
    /// The process its CPU and memory are measured from.
    root: Option<u32>,
    session: Option<herdr::Session>,
}

impl Sampler {
    fn sample(
        &mut self,
        store: &Store,
        drives: &[Drive],
        home: &std::path::Path,
    ) -> crate::Result<()> {
        let herdr = drives.iter().rev().find_map(|drive| match drive {
            Drive::Herdr(herdr) => Some(herdr),
            _ => None,
        });
        // Only the drive the host uses now may start a core to look; an
        // earlier one reads a core that still runs, or nothing.
        let core = match drives.last() {
            Some(Drive::HerdrCore(core)) => Some(core),
            _ => None,
        };
        let now = now();
        let day = start_of_day();
        let agents = store.agents(true)?;
        let has = |terminals| agents.iter().any(|agent| agent.terminals == terminals);
        // One list serves every herdr-core agent; failing, it proves nothing.
        // On a host that drives another backend now, a core that still runs
        // is read, but none is started just to look.
        let terminals = match core {
            _ if !has(Terminals::HerdrCore) => None,
            Some(core) => listed(core),
            None => HerdrCore::running_terminals().ok().flatten(),
        };
        // tmux lists its sessions in one call too, whatever the host drives
        // now: reading Sheprd's tmux server needs no setting.
        let tmux = TmuxDrive::new();
        let sessions = has(Terminals::Tmux)
            .then(|| tmux.terminals().ok())
            .flatten();
        let sheprd = SheprdDrive::new();
        let sheprd_terminals = has(Terminals::Sheprd)
            .then(SheprdDrive::running_terminals)
            .flatten();
        for mut agent in agents {
            let key = (agent.run, agent.position);
            let look = match agent.terminals {
                Terminals::Herdr => herdr
                    .map(|herdr| look_herdr(herdr, &agent.pane))
                    // Not driven since the daemon started: nothing here can
                    // see its pane, so only the day's limit ends it.
                    .unwrap_or_default(),
                Terminals::HerdrCore => terminals
                    .as_deref()
                    .map(|terminals| look_core(terminals, &agent.pane))
                    .unwrap_or_default(),
                Terminals::Tmux => sessions
                    .as_deref()
                    .map(|sessions| look_tmux(&tmux, sessions, &agent.pane))
                    .unwrap_or_default(),
                Terminals::Sheprd => sheprd_terminals
                    .as_deref()
                    .map(|terms| look_sheprd(&sheprd, terms, &agent.pane))
                    .unwrap_or_default(),
            };
            let since = if agent.existing {
                usage::existing_window(agent.started_at)
            } else {
                agent.started_at
            };
            if let Some(tokens) = usage::tokens(
                &agent.harness,
                &agent.cwd,
                since,
                look.session.as_ref(),
                home,
            ) {
                agent.tokens = Some(usage::subtract_tokens(tokens, agent.base_tokens));
            }
            if let Some(root) = look.root {
                let meter = self.meters.entry(key).or_insert_with(|| Meter::new(root));
                meter.sample();
                agent.cpu_ms = meter.cpu_ms().or(agent.cpu_ms);
                agent.peak_memory = meter.peak_memory().max(agent.peak_memory);
            }
            if look.quiet {
                self.idle_since.entry(key).or_insert(now);
            } else {
                self.idle_since.remove(&key);
            }
            let idle_long = self
                .idle_since
                .get(&key)
                .is_some_and(|since| now - since >= IDLE_DONE);
            agent.sampled_at = Some(now);
            if look.gone || idle_long || now - agent.started_at >= AT_MOST {
                agent.done_at = Some(now);
                self.forget(key);
            }
            if !store.sample_agent(&agent, day)? {
                self.forget(key);
            }
        }
        Ok(())
    }

    fn forget(&mut self, key: (i64, u32)) {
        self.meters.remove(&key);
        self.idle_since.remove(&key);
    }
}

/// A Herdr 1 pane: closed, or its shell back at the prompt, is gone.
fn look_herdr(herdr: &Herdr, pane: &str) -> Look {
    let agent = herdr.pane_agent(pane).ok();
    let process = herdr.process_info(pane);
    let gone = match &process {
        Ok(process) => process.at_prompt(),
        Err(herdr::Error::PaneNotFound { .. }) => true,
        Err(_) => false,
    };
    Look {
        gone,
        quiet: agent
            .as_ref()
            .and_then(|agent| agent.agent_status.as_deref())
            .is_some_and(|status| matches!(status, "idle" | "done")),
        root: process.ok().and_then(|process| process.shell_pid),
        session: agent.and_then(|agent| agent.agent_session),
    }
}

/// Every terminal the core keeps, or `None` when it cannot be read.
fn listed(core: &HerdrCore) -> Option<Vec<Terminal>> {
    core.terminals().ok()
}

/// A herdr-core terminal: removed, finished, or lost is gone. An agent's
/// terminal is kept, so a program that dies leaves it live with no process
/// and the reason it was lost. herdr-core reports no agent session, so
/// tokens come from the agent's recent files in its folder.
fn look_core(terminals: &[Terminal], address: &str) -> Look {
    let Some(terminal) = terminals
        .iter()
        .find(|terminal| terminal.address == address)
    else {
        return Look {
            gone: true,
            ..Look::default()
        };
    };
    Look {
        gone: terminal.state == TerminalState::Finished
            || (terminal.pid.is_none() && terminal.reason.is_some()),
        quiet: terminal
            .status
            .as_ref()
            .is_some_and(|status| matches!(status.state, StatusState::Idle | StatusState::Done)),
        root: terminal.pid.and_then(|pid| u32::try_from(pid).ok()),
        session: None,
    }
}

/// A tmux session: gone from the server, or its program ended, is gone.
/// Its chat reports idle and done; tokens come from the agent's files.
fn look_tmux(tmux: &TmuxDrive, sessions: &[TerminalInfo], id: &str) -> Look {
    let Some(session) = sessions.iter().find(|session| session.id.as_str() == id) else {
        return Look {
            gone: true,
            ..Look::default()
        };
    };
    let gone = !crate::tmux::live(session);
    Look {
        gone,
        quiet: crate::tmux::quiet(session),
        root: (!gone).then(|| tmux.root_pid(id)).flatten(),
        session: None,
    }
}

/// A Sheprd daemon terminal: removed or exited is gone; its chat reports idle/done.
fn look_sheprd(sheprd: &SheprdDrive, terminals: &[TerminalInfo], id: &str) -> Look {
    let Some(term) = terminals.iter().find(|term| term.id.as_str() == id) else {
        return Look {
            gone: true,
            ..Look::default()
        };
    };
    let gone = !crate::sheprd::live(term);
    Look {
        gone,
        quiet: crate::sheprd::quiet(term),
        root: (!gone).then(|| sheprd.root_pid(id)).flatten(),
        session: None,
    }
}

/// An agent's usage as reports describe it.
pub fn usage_of(agent: &AgentRow) -> sheprd_automation::report::Usage {
    sheprd_automation::report::Usage {
        tokens: agent.tokens,
        cpu_ms: agent.cpu_ms,
        peak_memory: agent.peak_memory,
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests;
