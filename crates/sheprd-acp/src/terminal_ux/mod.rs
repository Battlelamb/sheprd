//! First-class plain SSH and terminal UX for `sheprd-acp daemon`:
//! - Interactive fuzzy switcher TUI (`nucleo-matcher` + `ratatui`)
//! - Raw PTY passthrough with configurable prefix chords and local scrollback/copy mode
//! - Seamless rich chat attach reusing `crate::tui`
//! - Scriptable CLI subcommands (`ls`, `new`, `capture`, `send`, `wait`, `kill`, `pin`, `ssh`)

pub(crate) mod attach_chat;
pub(crate) mod attach_pty;
pub(crate) mod commands;
pub(crate) mod prefix;
pub(crate) mod scrollback_view;
pub(crate) mod ssh;
pub(crate) mod switcher;
pub(crate) mod transport;

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use sheprd_chat_protocol::Agent;
use sheprd_daemon::protocol::{BootPolicy, Op, ReplyBody};

pub(crate) use ssh::SshOptions;

use prefix::PrefixKey;
use switcher::{
    SwitcherOutcome,
    model::{SessionTarget, cycle_session_in_workspace, resolve_target},
};
use transport::HostClient;

/// What `sheprd-acp new [TARGET]` creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewTarget {
    Shell,
    Chat(Agent),
}

/// Parsed options for `sheprd-acp new`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NewOptions {
    pub target: NewTarget,
    pub cwd: Option<PathBuf>,
    pub label: Option<String>,
    pub no_attach: bool,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
    pub argv: Vec<String>,
}

/// Parsed options for `sheprd-acp capture`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CaptureOptions {
    pub target: String,
    pub lines: Option<usize>,
    pub max_bytes: Option<usize>,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
}

/// Parsed options for `sheprd-acp send`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SendOptions {
    pub target: String,
    pub text: String,
    pub no_newline: bool,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
}

/// Condition awaited by `sheprd-acp wait <id> --until ...`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WaitCondition {
    Idle,
    Blocked,
    Exit,
}

impl WaitCondition {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Blocked => "blocked",
            Self::Exit => "exit",
        }
    }
}

/// Parsed options for `sheprd-acp wait`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitOptions {
    pub target: String,
    pub until: WaitCondition,
    pub timeout_secs: Option<u64>,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
}

/// Parsed options for `sheprd-acp kill`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KillOptions {
    pub target: String,
    pub delete: bool,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
}

/// Parsed options for `sheprd-acp pin`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PinOptions {
    pub target: String,
    pub policy: BootPolicy,
    pub json: bool,
    pub state_dir: Option<PathBuf>,
}

/// Parsed daemon client CLI subcommand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClientCommand {
    Attach {
        target: Option<String>,
        state_dir: Option<PathBuf>,
    },
    Ls {
        json: bool,
        state_dir: Option<PathBuf>,
    },
    New(NewOptions),
    Capture(CaptureOptions),
    Send(SendOptions),
    Wait(WaitOptions),
    Kill(KillOptions),
    Pin(PinOptions),
    Ssh(SshOptions),
}

/// How an attached terminal or chat view exited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AttachOutcome {
    /// Detached cleanly via `Prefix + d` (session stays running).
    Detached,
    /// User pressed `Prefix + s` to jump via the fuzzy switcher.
    OpenSwitcher,
    /// User pressed `Prefix + c` to create a new session in the workspace.
    NewSession,
    /// User pressed `Prefix + n` to cycle to the next session.
    NextSession,
    /// User pressed `Prefix + p` to cycle to the previous session.
    PrevSession,
    /// The underlying shell or chat explicitly exited (`Exited` / `Bye`).
    SessionEnded(String),
    /// The transport dropped unexpectedly (e.g. transient SSH disconnect) while
    /// the remote/daemon session may still be running.
    Disconnected(String),
}

/// Executes a parsed [`ClientCommand`].
pub(crate) fn run(command: ClientCommand) -> Result<()> {
    match command {
        ClientCommand::Attach { target, state_dir } => {
            let mut host = HostClient::connect_local(state_dir)?;
            run_attach_entry(&mut host, target.as_deref())
        }
        ClientCommand::Ls { json, state_dir } => {
            let mut host = HostClient::connect_local(state_dir)?;
            commands::run_ls(&mut host, json)
        }
        ClientCommand::New(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            if let Some(target) = commands::run_new(&mut host, &options)? {
                run_interactive_loop(&mut host, ActiveView::Attach(target))?;
            }
            Ok(())
        }
        ClientCommand::Capture(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            commands::run_capture(&mut host, &options)
        }
        ClientCommand::Send(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            commands::run_send(&mut host, &options)
        }
        ClientCommand::Wait(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            commands::run_wait(&mut host, &options)
        }
        ClientCommand::Kill(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            commands::run_kill(&mut host, &options)
        }
        ClientCommand::Pin(options) => {
            let mut host = HostClient::connect_local(options.state_dir.clone())?;
            commands::run_pin(&mut host, &options)
        }
        ClientCommand::Ssh(options) => {
            let target = options.target.clone();
            let mut host = HostClient::connect_ssh(options)?;
            run_attach_entry(&mut host, target.as_deref())
        }
    }
}

fn run_attach_entry(host: &mut HostClient, target: Option<&str>) -> Result<()> {
    let initial = match target {
        Some(query) => {
            let snapshot = host.list_state()?;
            let resolved = resolve_target(&snapshot, query, true)
                .ok_or_else(|| anyhow!("no session matching `{query}`"))?;
            ActiveView::Attach(resolved)
        }
        None => ActiveView::Switcher {
            start_in_new_picker: false,
            preferred_target: None,
        },
    };
    run_interactive_loop(host, initial)
}

enum ActiveView {
    Switcher {
        start_in_new_picker: bool,
        preferred_target: Option<SessionTarget>,
    },
    Attach(SessionTarget),
}

fn run_interactive_loop(host: &mut HostClient, mut view: ActiveView) -> Result<()> {
    let prefix = PrefixKey::from_env();
    loop {
        match view {
            ActiveView::Switcher {
                start_in_new_picker,
                preferred_target,
            } => match switcher::run(host, prefix, start_in_new_picker, preferred_target)? {
                SwitcherOutcome::Attach(target) => {
                    view = ActiveView::Attach(target);
                }
                SwitcherOutcome::NewShell { workspace_id, cwd } => {
                    let target = spawn_shell_for_attach(host, workspace_id, cwd)?;
                    view = ActiveView::Attach(target);
                }
                SwitcherOutcome::NewChat {
                    workspace_id,
                    cwd,
                    agent,
                } => {
                    let target = create_chat_for_attach(host, workspace_id, cwd, agent)?;
                    view = ActiveView::Attach(target);
                }
                SwitcherOutcome::Quit => return Ok(()),
            },
            ActiveView::Attach(target) => {
                let outcome = match &target {
                    SessionTarget::Terminal(id) => attach_pty::run(host, id, prefix)?,
                    SessionTarget::Chat {
                        thread_id,
                        endpoint_id,
                    } => attach_chat::run(host, *thread_id, endpoint_id, prefix)?,
                };
                match outcome {
                    AttachOutcome::Detached => {
                        eprintln!("sheprd-acp: detached from {}", target.id_str());
                        return Ok(());
                    }
                    AttachOutcome::OpenSwitcher => {
                        view = ActiveView::Switcher {
                            start_in_new_picker: false,
                            preferred_target: Some(target),
                        };
                    }
                    AttachOutcome::NewSession => {
                        view = ActiveView::Switcher {
                            start_in_new_picker: true,
                            preferred_target: Some(target),
                        };
                    }
                    AttachOutcome::NextSession => {
                        let snapshot = host.list_state()?;
                        view = match cycle_session_in_workspace(&snapshot, &target, true) {
                            Some(next) => ActiveView::Attach(next),
                            None => ActiveView::Attach(target),
                        };
                    }
                    AttachOutcome::PrevSession => {
                        let snapshot = host.list_state()?;
                        view = match cycle_session_in_workspace(&snapshot, &target, false) {
                            Some(prev) => ActiveView::Attach(prev),
                            None => ActiveView::Attach(target),
                        };
                    }
                    AttachOutcome::SessionEnded(reason) => {
                        eprintln!("sheprd-acp: {reason}");
                        return Ok(());
                    }
                    AttachOutcome::Disconnected(reason) => {
                        eprintln!("sheprd-acp: {reason}; reconnecting...");
                        host.reconnect_with_backoff()?;
                        let snapshot = host.list_state()?;
                        if is_target_live(&snapshot, &target) {
                            view = ActiveView::Attach(target);
                        } else {
                            eprintln!("sheprd-acp: session {} ended", target.id_str());
                            return Ok(());
                        }
                    }
                }
            }
        }
    }
}

/// Returns `true` if `target` is still present and not exited/closed/archived
/// in `snapshot` (used after reconnecting an attached view).
pub(crate) fn is_target_live(
    snapshot: &sheprd_daemon::protocol::StateSnapshot,
    target: &SessionTarget,
) -> bool {
    use sheprd_daemon::protocol::RunState;
    match target {
        SessionTarget::Terminal(id) => snapshot.terminals.iter().any(|t| {
            &t.id == id
                && !t.closed
                && !matches!(
                    t.run_state,
                    RunState::Exited | RunState::Crashed | RunState::Lost
                )
        }),
        SessionTarget::Chat { thread_id, .. } => snapshot.chats.iter().any(|c| {
            &c.thread_id == thread_id
                && !c.archived
                && !matches!(c.run_state, RunState::Exited | RunState::Lost)
        }),
    }
}

fn spawn_shell_for_attach(
    host: &mut HostClient,
    workspace_id: Option<String>,
    cwd: String,
) -> Result<SessionTarget> {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((120, 40));
    let reply = host.call(Op::SpawnTerminal {
        workspace_id,
        cwd,
        argv: Vec::new(),
        env: Vec::new(),
        cols: cols.max(20),
        rows: rows.max(5),
        boot_policy: BootPolicy::Shell,
        label: None,
        labels: std::collections::BTreeMap::new(),
    })?;
    let ReplyBody::Terminal(record) = reply else {
        bail!("unexpected reply to SpawnTerminal: {reply:?}");
    };
    Ok(SessionTarget::Terminal(record.id))
}

fn create_chat_for_attach(
    host: &mut HostClient,
    workspace_id: Option<String>,
    cwd: String,
    agent: Agent,
) -> Result<SessionTarget> {
    let reply = host.call(Op::CreateChat {
        workspace_id,
        cwd,
        agent,
        model: None,
        mode: None,
        auto_accept: false,
        prompt: None,
        title: None,
        resume_session_id: None,
        continue_from: None,
        find_file: None,
    })?;
    let ReplyBody::Chat(record) = reply else {
        bail!("unexpected reply to CreateChat: {reply:?}");
    };
    Ok(SessionTarget::Chat {
        thread_id: record.thread_id,
        endpoint_id: record.endpoint_id,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
