//! Keep the provider's session on the machine that owns the tmux terminal.
//!
//! A chat reopens in its pane after a reboot, or on the same boot once the
//! tmux server that ran it stopped (`sheprd_tmux`'s recovery records). The
//! reopened helper starts no agent until it has proved the previous chat
//! gone: it holds the pane's lock, which the previous helper held for its
//! whole life, and finds the agent that helper last started, with every
//! tool in that agent's process group, ended.
use super::{Agent, AgentChoice, Continuity, EndpointId, Path, PathBuf};
use anyhow::{Context as _, ensure};
use sheprd_backend::TerminalId;
use sheprd_tmux::{ChatRecovery, Tmux};
use std::{
    fs::File,
    time::{Duration, Instant},
};

/// How long a reopened chat waits for the previous agent to finish ending,
/// as one left without its helper does once its input closes.
const PREVIOUS_AGENT_WAIT: Duration = Duration::from_secs(10);
const PREVIOUS_AGENT_POLL: Duration = Duration::from_millis(250);

/// Where tmux recovery records live on this host, as `sheprd_tmux` writes
/// them.
fn state_dir() -> Option<PathBuf> {
    sheprd_chat_protocol::restore::restore_dir().map(|dir| dir.join("tmux"))
}

/// The agent the chat in pane `id` last started.
fn agent_path(dir: &Path, id: &TerminalId) -> PathBuf {
    dir.join(format!("{id}.agent"))
}

/// Held for the whole life of a built-in chat that listens in a Sheprd tmux
/// pane, before its agent starts. Refuses while the pane's previous chat
/// still runs, or after `PREVIOUS_AGENT_WAIT` while the agent it started,
/// or a tool in that agent's group, does. No record of a previous agent
/// means none could be reopened on the same boot.
pub(crate) fn guard(agent: &AgentChoice, attach: bool) -> anyhow::Result<Option<File>> {
    let Some(id) = Tmux::caller() else {
        return Ok(None);
    };
    if !attach || !matches!(agent, AgentChoice::Builtin { .. }) {
        return Ok(None);
    }
    let dir = state_dir().context("no chat state directory")?;
    guard_in(&dir, &id, PREVIOUS_AGENT_WAIT).map(Some)
}

fn guard_in(dir: &Path, id: &TerminalId, wait: Duration) -> anyhow::Result<File> {
    let lock = super::core::lock_named(dir, &format!("{id}.lock"))
        .context("this tmux chat already has an owner")?;
    let previous = agent_path(dir, id);
    let deadline = Instant::now() + wait;
    while previous.try_exists()? && !super::core::recorded_agent_gone(&previous)? {
        ensure!(
            Instant::now() < deadline,
            "the chat's previous agent, or a tool it started, is still running; end it to reopen this chat"
        );
        std::thread::sleep(PREVIOUS_AGENT_POLL);
    }
    // That agent is gone: its record must not stand for the next one, should
    // recording that one fail.
    match std::fs::remove_file(&previous) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    Ok(lock)
}

#[derive(Clone)]
pub(super) struct Keeper {
    id: TerminalId,
    cwd: PathBuf,
    chat: ChatRecovery,
    dir: PathBuf,
}

impl Keeper {
    pub(super) fn new(
        endpoint: Option<&EndpointId>,
        agent: &AgentChoice,
        adapter: bool,
        cwd: &Path,
    ) -> Option<Self> {
        let id = Tmux::caller()?;
        let AgentChoice::Builtin { agent, args } = agent else {
            return None;
        };
        Some(Self {
            id,
            cwd: cwd.into(),
            chat: ChatRecovery {
                agent: *agent,
                adapter,
                args: args
                    .iter()
                    .map(|arg| arg.to_str().map(str::to_owned))
                    .collect::<Option<_>>()?,
                endpoint: endpoint?.to_string(),
                session: String::new(),
                helper: std::env::current_exe().ok()?,
                directories: Default::default(),
            },
            dir: state_dir()?,
        })
    }

    fn agent(&self) -> PathBuf {
        agent_path(&self.dir, &self.id)
    }
}

impl Continuity for Keeper {
    /// Records the agent a reopened chat must find gone. Without it the
    /// chat keeps no record, so it is never reopened beside this agent.
    fn agent_started(&self, pid: u32) -> anyhow::Result<()> {
        let recorded = super::core::record_agent(&self.agent(), pid);
        if recorded.is_err() {
            // Never leave an earlier or partial record that `opened` could
            // take for this agent's.
            let _ = std::fs::remove_file(self.agent());
        }
        recorded
    }

    fn hold_for_switch(&self) -> crate::Result<()> {
        Ok(Tmux::new(0).close_chat(&self.id)?)
    }

    fn switched(&mut self, agent: Agent) {
        self.chat.agent = agent;
        self.chat.args.clear();
    }

    fn agent_switched(&mut self, pid: u32) {
        if let Err(error) = self.agent_started(pid) {
            eprintln!("sheprd-acp: this tmux chat cannot be reopened if it is lost: {error:#}");
        }
    }

    fn opened(&self, session: &str) {
        if !self.agent().is_file() {
            // The agent is unknown, so a reopened chat could not prove it
            // gone: keep nothing rather than risk two agents on a session.
            self.ended();
            return;
        }
        let directories = sheprd_client::herdr::AgentKind::parse(self.chat.agent.name())
            .into_iter()
            .flat_map(sheprd_client::herdr::sessions::environment_keys)
            .filter_map(|key| Some(((*key).to_owned(), std::env::var(key).ok()?)))
            .collect();
        let chat = ChatRecovery {
            directories,
            session: session.into(),
            ..self.chat.clone()
        };
        if let Err(error) = Tmux::new(0).keep_chat(&self.id, self.cwd.clone(), chat) {
            self.ended();
            eprintln!("sheprd-acp: could not keep tmux chat: {error}");
        }
    }

    fn ended(&self) {
        if let Err(error) = Tmux::new(0).close_chat(&self.id) {
            eprintln!("sheprd-acp: could not close tmux chat record: {error}");
        }
        let _ = std::fs::remove_file(self.agent());
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt as _;

    #[test]
    fn a_reopened_chat_waits_for_the_previous_helper_and_agent() {
        let dir = tempfile::tempdir().unwrap();
        // One pane per case: a parallel test's fork can hold a copy of a
        // released lock until it execs.
        let pane = |name| Tmux::named_id(name).unwrap();
        let record = |id: &TerminalId, pid| {
            super::super::core::record_agent(&agent_path(dir.path(), id), pid).unwrap();
        };

        // Nothing recorded: nothing to wait for, but the previous helper
        // still holds the pane.
        let id = pane("held");
        let _held = guard_in(dir.path(), &id, Duration::ZERO).unwrap();
        assert!(guard_in(dir.path(), &id, Duration::ZERO).is_err());

        // Its agent, this test, still runs.
        let id = pane("running");
        record(&id, std::process::id());
        let error = guard_in(dir.path(), &id, Duration::ZERO).unwrap_err();
        assert!(error.to_string().contains("still running"), "{error:#}");

        // An agent that ends, with its whole group, is waited for.
        let id = pane("ending");
        let mut child = sheprd_client::new_command("/bin/sh")
            .args(["-c", "sleep 0.3"])
            .process_group(0)
            .spawn()
            .unwrap();
        record(&id, child.id());
        let waiter = std::thread::spawn(move || child.wait().unwrap());
        guard_in(dir.path(), &id, Duration::from_secs(5)).unwrap();
        waiter.join().unwrap();
        assert!(
            !agent_path(dir.path(), &id).exists(),
            "a proved-gone agent's record is forgotten"
        );

        // An unreadable record is doubt, not proof.
        let id = pane("unreadable");
        std::fs::write(agent_path(dir.path(), &id), "{").unwrap();
        assert!(guard_in(dir.path(), &id, Duration::ZERO).is_err());
    }

    #[test]
    fn a_chat_whose_agent_was_not_recorded_keeps_no_earlier_record() {
        let dir = tempfile::tempdir().unwrap();
        let keeper = Keeper {
            id: Tmux::named_id("unrecorded").unwrap(),
            cwd: dir.path().into(),
            chat: ChatRecovery {
                agent: Agent::Claude,
                adapter: false,
                args: Vec::new(),
                endpoint: EndpointId::random().to_string(),
                session: String::new(),
                helper: "/tools/sheprd-acp".into(),
                directories: Default::default(),
            },
            dir: dir.path().into(),
        };
        std::fs::write(keeper.agent(), r#"{"pid":1,"started":"earlier"}"#).unwrap();
        // An agent that already ended cannot be recorded.
        let mut child = sheprd_client::new_command("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(keeper.agent_started(pid).is_err());
        assert!(!keeper.agent().exists(), "the earlier record went with it");
    }
}
