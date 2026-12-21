//! Publishes this chat's attach endpoint on its own `herdr-core` terminal
//! (`terminal.label` with `acp=<endpoint>`) so Sheprd can attach a native chat
//! view even when `sheprd-acp` was started directly in a shell or via `hc`
//! without pre-labelling the terminal.

use super::*;
use sheprd_chat_protocol::TOKEN;
use sheprd_core_client::{
    Core, Endpoint,
    wire::{Foreground, Terminal, TerminalState},
};
use std::{collections::BTreeMap, ffi::OsString};

/// Retry schedule for transient core errors or a shell whose foreground
/// process has not yet switched to this process.
const RETRY_DELAYS: &[Duration] = &[
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
    Duration::from_secs(2),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CoreTarget {
    pub(super) terminal: String,
    pub(super) socket: PathBuf,
}

impl CoreTarget {
    pub(super) fn from_env() -> Option<Self> {
        Self::from_var(|name| std::env::var_os(name))
    }

    /// Reads only the identity variables `herdr-core` injects into its own
    /// terminal (`HC_TERMINAL_ID` and `HC_TERMINAL_SOCKET`), never `HC_SOCKET`,
    /// which may point to a caller's unrelated core.
    pub(super) fn from_var(var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let terminal = var("HC_TERMINAL_ID")?.into_string().ok()?;
        let socket = PathBuf::from(var("HC_TERMINAL_SOCKET")?);
        if terminal.is_empty() || terminal.contains('/') || !socket.is_absolute() {
            return None;
        }
        Some(Self { terminal, socket })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Done,
    Retry,
    Stop,
}

fn is_chat_program(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    matches!(name, "herdr-acp" | "sheprd-acp")
}

fn owns_terminal(terminal: &Terminal, pid: i32) -> bool {
    terminal.pid == Some(pid)
        || terminal
            .foreground
            .as_ref()
            .is_some_and(|front| front.pid == pid)
}

fn other_chat_in_front(front: &Foreground, pid: i32) -> bool {
    front.pid != pid && is_chat_program(&front.name)
}

fn announce_once(target: &CoreTarget, endpoint: &str, pid: i32) -> Outcome {
    let Ok(core) = Core::connect(&Endpoint {
        socket: target.socket.clone(),
        session: "default".to_owned(),
    }) else {
        return Outcome::Retry;
    };
    let Ok(listed) = core.list(false) else {
        return Outcome::Retry;
    };
    let Some(terminal) = listed
        .terminals
        .iter()
        .find(|terminal| terminal.address == target.terminal)
    else {
        return Outcome::Stop;
    };
    if terminal.state != TerminalState::Live {
        return Outcome::Stop;
    }
    if terminal
        .labels
        .get(TOKEN)
        .is_some_and(|current| current == endpoint)
    {
        return Outcome::Done;
    }
    if !owns_terminal(terminal, pid) {
        if terminal
            .foreground
            .as_ref()
            .is_some_and(|front| other_chat_in_front(front, pid))
        {
            return Outcome::Stop;
        }
        return Outcome::Retry;
    }
    match core.label(&target.terminal, &BTreeMap::from([(TOKEN, endpoint)])) {
        Ok(_) => Outcome::Done,
        Err(_) => Outcome::Retry,
    }
}

fn wait_for_endpoint(mailbox: &(Mutex<Mailbox>, Condvar)) -> Option<String> {
    let (lock, wake) = mailbox;
    let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if state.closing {
            return None;
        }
        if let Some(endpoint) = state.endpoint.take() {
            return Some(endpoint);
        }
        state = wake.wait(state).unwrap_or_else(PoisonError::into_inner);
    }
}

fn run_core(
    target: CoreTarget,
    endpoint: Option<String>,
    pid: i32,
    delays: &[Duration],
    mailbox: &(Mutex<Mailbox>, Condvar),
) {
    let Some(endpoint) = endpoint.or_else(|| wait_for_endpoint(mailbox)) else {
        return;
    };
    let (lock, wake) = mailbox;
    let mut attempt = 0;
    loop {
        if lock.lock().unwrap_or_else(PoisonError::into_inner).closing {
            return;
        }
        match announce_once(&target, &endpoint, pid) {
            Outcome::Done | Outcome::Stop => return,
            Outcome::Retry => {
                let Some(&delay) = delays.get(attempt) else {
                    return;
                };
                attempt += 1;
                let state = lock.lock().unwrap_or_else(PoisonError::into_inner);
                if state.closing {
                    return;
                }
                let (state, _) = wake
                    .wait_timeout(state, delay)
                    .unwrap_or_else(PoisonError::into_inner);
                if state.closing {
                    return;
                }
            }
        }
    }
}

impl Reporter {
    /// Publishes `endpoint` on `target`, when already listening or retrying a
    /// transient bind failure (`wait_for_endpoint`).
    pub(super) fn on_core_target(
        target: CoreTarget,
        endpoint: Option<String>,
        wait_for_endpoint: bool,
    ) -> Result<Option<Self>> {
        if endpoint.is_none() && !wait_for_endpoint {
            return Ok(None);
        }
        let Ok(pid) = i32::try_from(std::process::id()) else {
            return Ok(None);
        };
        Self::start_core(target, endpoint, pid, RETRY_DELAYS).map(Some)
    }

    /// Publishes `endpoint` on this process's `herdr-core` terminal, when
    /// running inside one and either already listening or retrying a transient
    /// bind failure (`wait_for_endpoint`).
    #[cfg(test)]
    pub(crate) fn on_core(
        endpoint: Option<String>,
        wait_for_endpoint: bool,
    ) -> Result<Option<Self>> {
        let Some(target) = CoreTarget::from_env() else {
            return Ok(None);
        };
        Self::on_core_target(target, endpoint, wait_for_endpoint)
    }

    pub(super) fn start_core(
        target: CoreTarget,
        endpoint: Option<String>,
        pid: i32,
        delays: &'static [Duration],
    ) -> Result<Self> {
        let mailbox = Arc::new((Mutex::new(Mailbox::default()), Condvar::new()));
        let shared = Arc::clone(&mailbox);
        let handle = thread::Builder::new()
            .name("core-report".to_owned())
            .spawn(move || run_core(target, endpoint, pid, delays, &shared))?;
        Ok(Self {
            handle: Some(handle),
            mailbox,
        })
    }
}
