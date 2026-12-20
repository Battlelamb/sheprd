//! Off-UI-thread connector for local and remote `sheprd-acp daemon` backends.
//!
//! `Host::Local` connects directly over `private_endpoint` (Unix domain socket
//! or Windows named pipe) via [`DaemonClient::connect_default`].
//! `Host::Remote(scope)` connects lazily on demand over `multiplex` v3
//! (`SHEPRD_CHAT_MUX_VERSION=3 sheprd-acp multiplex`) through the host's
//! existing SSH, WSL, or cloud command transport.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

#[cfg(not(test))]
use sheprd_chat_protocol::ClientKind;
use sheprd_client::ConnectTarget;
#[cfg(not(test))]
use sheprd_daemon::client::{ConnectOptions, DaemonClient, MuxV3Client};
use sheprd_daemon::{
    client::{CHAT_MUX_VERSION_ENV, SheprdBackend},
    protocol::MULTIPLEX_V3,
};

use super::{Error, Host};

const LOCAL_RETRY_COOLDOWN: Duration = Duration::from_secs(3);
const REMOTE_RETRY_COOLDOWN: Duration = Duration::from_secs(15);
/// How long a remote `sheprd-acp multiplex` v3 launch may take to start the
/// remote daemon and send its v3 `Hello`.
#[cfg(not(test))]
const REMOTE_HELLO_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(test)]
type TestConnector =
    Arc<dyn Fn(&Host, Option<&ConnectTarget>, usize) -> Result<SheprdBackend, Error> + Send + Sync>;

#[cfg(test)]
type TestSshGeneration = Arc<dyn Fn(&str) -> u64 + Send + Sync>;

/// Lifecycle of one host's connection to `sheprd-acp daemon`.
#[derive(Default)]
pub(super) enum SheprdHubState {
    #[default]
    Idle,
    Connecting(Receiver<Result<SheprdBackend, Error>>),
    Ready(SheprdBackend),
    Unavailable(Arc<Error>, Instant),
}

#[derive(Default)]
struct SheprdHostSlot {
    state: SheprdHubState,
    target: Option<ConnectTarget>,
    ssh_generation: Option<u64>,
    /// Set when a `Ready` backend was retired outside `poll()` (for example by
    /// `ensure_connected` after an SSH generation rollover) so the next
    /// `poll_sheprd_hub` still marks existing panes on this host stale.
    stale_pending: bool,
}

/// Whether a connection ask waits out a prior failure's cooldown or retries
/// immediately for an explicit user start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConnectMode {
    Lazy,
    Immediate,
}

/// Manages per-host background connections to `sheprd-acp daemon` without ever
/// blocking the GPUI UI thread.
#[derive(Default)]
pub(super) struct SheprdHub {
    hosts: HashMap<Host, SheprdHostSlot>,
    scrollback: usize,
    #[cfg(test)]
    connector: Option<TestConnector>,
    #[cfg(test)]
    ssh_generation: Option<TestSshGeneration>,
}

impl SheprdHub {
    fn ssh_generation_for(&self, target: Option<&ConnectTarget>) -> Option<u64> {
        let Some(ConnectTarget::Ssh { target, .. }) = target else {
            return None;
        };
        #[cfg(test)]
        if let Some(lookup) = &self.ssh_generation {
            return Some(lookup(target));
        }
        Some(sheprd_client::shared_generation(target))
    }

    pub(super) fn backend(&self, host: &Host) -> Option<&SheprdBackend> {
        let slot = self.hosts.get(host)?;
        if slot.ssh_generation != self.ssh_generation_for(slot.target.as_ref()) {
            return None;
        }
        match &slot.state {
            SheprdHubState::Ready(backend) if backend.client().is_connected() => Some(backend),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self, host: &Host) -> bool {
        self.hosts
            .get(host)
            .is_none_or(|slot| matches!(slot.state, SheprdHubState::Idle))
    }

    #[cfg(test)]
    pub(super) fn is_all_idle(&self) -> bool {
        self.hosts
            .values()
            .all(|slot| matches!(slot.state, SheprdHubState::Idle))
    }

    #[cfg(test)]
    pub(super) fn set_connector_for_test(
        &mut self,
        connector: impl Fn(&Host, Option<&ConnectTarget>, usize) -> Result<SheprdBackend, Error>
        + Send
        + Sync
        + 'static,
    ) {
        self.connector = Some(Arc::new(connector));
    }

    #[cfg(test)]
    pub(super) fn set_ssh_generation_for_test(
        &mut self,
        lookup: impl Fn(&str) -> u64 + Send + Sync + 'static,
    ) {
        self.ssh_generation = Some(Arc::new(lookup));
    }

    #[cfg(test)]
    pub(super) fn insert_ready_for_test(
        &mut self,
        host: Host,
        target: Option<ConnectTarget>,
        backend: SheprdBackend,
    ) {
        let ssh_generation = self.ssh_generation_for(target.as_ref());
        self.hosts.insert(
            host,
            SheprdHostSlot {
                state: SheprdHubState::Ready(backend),
                target,
                ssh_generation,
                stale_pending: false,
            },
        );
    }

    pub(super) fn unavailable_error(&self, host: &Host) -> Option<Arc<Error>> {
        match &self.hosts.get(host)?.state {
            SheprdHubState::Unavailable(error, _) => Some(Arc::clone(error)),
            _ => None,
        }
    }

    pub(super) fn remote_hosts(&self) -> impl Iterator<Item = &Host> {
        self.hosts
            .keys()
            .filter(|host| matches!(host, Host::Remote(_)))
    }

    pub(super) fn forget(&mut self, host: &Host) {
        if let Some(slot) = self.hosts.remove(host)
            && let SheprdHubState::Ready(backend) = slot.state
        {
            retire_backend(backend);
        }
    }

    pub(super) fn set_scrollback(&mut self, scrollback: usize) {
        self.scrollback = scrollback;
        for slot in self.hosts.values_mut() {
            if let SheprdHubState::Ready(backend) = &mut slot.state {
                backend.set_scrollback(scrollback);
            }
        }
    }

    /// Starts connecting to `host`'s `sheprd-acp daemon` on a worker thread if
    /// idle, disconnected, target-changed, forced by an explicit start, or past
    /// a previous failure's cooldown.
    pub(super) fn ensure_connected(
        &mut self,
        host: Host,
        target: Option<ConnectTarget>,
        scrollback: usize,
        mode: ConnectMode,
    ) {
        self.scrollback = scrollback;
        let cooldown = match host {
            Host::Local => LOCAL_RETRY_COOLDOWN,
            Host::Remote(_) => REMOTE_RETRY_COOLDOWN,
        };
        #[cfg(test)]
        let connector = self.connector.clone();
        let ssh_generation = self.ssh_generation_for(target.as_ref());
        let slot = self.hosts.entry(host.clone()).or_default();
        if slot.target != target || slot.ssh_generation != ssh_generation {
            let old = std::mem::replace(&mut slot.state, SheprdHubState::Idle);
            if let SheprdHubState::Ready(backend) = old {
                retire_backend(backend);
                slot.stale_pending = true;
            }
            slot.target.clone_from(&target);
            slot.ssh_generation = ssh_generation;
        }
        let should_connect = match &slot.state {
            SheprdHubState::Idle => true,
            SheprdHubState::Connecting(_) => false,
            SheprdHubState::Ready(backend) => !backend.client().is_connected(),
            SheprdHubState::Unavailable(_, at) => {
                mode == ConnectMode::Immediate || at.elapsed() >= cooldown
            }
        };
        if !should_connect {
            return;
        }
        if let SheprdHubState::Ready(backend) =
            std::mem::replace(&mut slot.state, SheprdHubState::Idle)
        {
            retire_backend(backend);
            slot.stale_pending = true;
        }
        let (tx, rx) = sync_channel(1);
        let thread_name = match host {
            Host::Local => "sheprd-daemon-connect",
            Host::Remote(_) => "sheprd-daemon-remote",
        };
        let started = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                #[cfg(test)]
                let result = match connector {
                    Some(connector) => connector(&host, target.as_ref(), scrollback),
                    // Unit tests must never auto-start a real host daemon or dial
                    // a real remote machine unless they install a test connector.
                    None => Err(Error::Daemon(sheprd_daemon::Error::Disconnected)),
                };
                #[cfg(not(test))]
                let result = connect_host(&host, target.as_ref(), scrollback);
                let _ = tx.send(result);
            });
        match started {
            Ok(_) => slot.state = SheprdHubState::Connecting(rx),
            Err(error) => {
                slot.state =
                    SheprdHubState::Unavailable(Arc::new(Error::Worker(error)), Instant::now());
            }
        }
    }

    /// Drains any finished background connection attempts and notices drops or
    /// SSH shared-connection generation changes. Returns `(host, stale_views)`
    /// for every host whose readiness changed or whose previous `Ready`
    /// backend was retired.
    pub(super) fn poll(&mut self) -> Vec<(Host, bool)> {
        let mut transitions = Vec::new();
        let generations: Vec<(Host, Option<u64>)> = self
            .hosts
            .iter()
            .map(|(host, slot)| (host.clone(), self.ssh_generation_for(slot.target.as_ref())))
            .collect();
        for (host, current_gen) in generations {
            let Some(slot) = self.hosts.get_mut(&host) else {
                continue;
            };
            let mut stale_views = std::mem::take(&mut slot.stale_pending);
            let mut changed = stale_views;
            if slot.ssh_generation != current_gen {
                let old = std::mem::replace(&mut slot.state, SheprdHubState::Idle);
                if let SheprdHubState::Ready(backend) = old {
                    retire_backend(backend);
                    stale_views = true;
                    changed = true;
                } else if !matches!(old, SheprdHubState::Idle) {
                    changed = true;
                }
                slot.ssh_generation = current_gen;
                if changed {
                    transitions.push((host, stale_views));
                }
                continue;
            }
            match &slot.state {
                SheprdHubState::Ready(backend) if !backend.client().is_connected() => {
                    if let SheprdHubState::Ready(old) =
                        std::mem::replace(&mut slot.state, SheprdHubState::Idle)
                    {
                        retire_backend(old);
                    }
                    stale_views = true;
                    changed = true;
                }
                SheprdHubState::Connecting(rx) => match rx.try_recv() {
                    Ok(Ok(mut backend)) => {
                        backend.set_scrollback(self.scrollback);
                        slot.state = SheprdHubState::Ready(backend);
                        changed = true;
                    }
                    Ok(Err(error)) => {
                        slot.state = SheprdHubState::Unavailable(Arc::new(error), Instant::now());
                        changed = true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        slot.state = SheprdHubState::Unavailable(
                            Arc::new(Error::Daemon(sheprd_daemon::Error::Disconnected)),
                            Instant::now(),
                        );
                        changed = true;
                    }
                    Err(TryRecvError::Empty) => {}
                },
                _ => {}
            }
            if changed {
                transitions.push((host, stale_views));
            }
        }
        transitions
    }
}

/// Immediately closes `backend`'s streams without blocking the UI thread and
/// drops the handle on a background thread so any owned SSH/WSL/cloud child
/// process is reaped off the UI thread.
fn retire_backend(backend: SheprdBackend) {
    backend.client().close();
    let _ = std::thread::Builder::new()
        .name("sheprd-daemon-retire".into())
        .spawn(move || drop(backend));
}

/// Remote `/bin/sh` script that launches `sheprd-acp multiplex` in v3 mode
/// using Sheprd's existing remote `sheprd-acp` discovery paths.
pub(super) fn remote_multiplex_v3_script() -> String {
    format!(
        r#"{}
export {CHAT_MUX_VERSION_ENV}={MULTIPLEX_V3}
exec "${{daemon_acp:-$first_acp}}" multiplex"#,
        crate::chat::remote_daemon_probe_script()
    )
}

/// Maps remote `multiplex` v3 handshake failures into clear user-facing errors
/// when the remote host's `sheprd-acp` predates v3 or is missing.
pub(super) fn map_remote_mux_error(err: sheprd_daemon::Error) -> Error {
    use sheprd_chat_protocol::mux::Error as MuxError;
    match err {
        sheprd_daemon::Error::Mux(MuxError::Version(version)) => {
            Error::SheprdUnsupportedMultiplex { version }
        }
        sheprd_daemon::Error::Mux(
            MuxError::NotMultiplexer
            | MuxError::UnknownKind(_)
            | MuxError::Malformed(_)
            | MuxError::Unexpected(_),
        ) => Error::SheprdRemoteUnavailable,
        other => Error::from(other),
    }
}

#[cfg(not(test))]
fn connect_host(
    host: &Host,
    target: Option<&ConnectTarget>,
    scrollback: usize,
) -> Result<SheprdBackend, Error> {
    match host {
        Host::Local => connect_local(scrollback),
        Host::Remote(_) => connect_remote(target, scrollback),
    }
}

#[cfg(not(test))]
fn connect_local(scrollback: usize) -> Result<SheprdBackend, Error> {
    DaemonClient::connect_default(ConnectOptions {
        client: ClientKind::Gui,
        auto_start: true,
        binary: crate::bundled::locate(crate::bundled::SHEPRD_ACP),
        ..ConnectOptions::default()
    })
    .map(|client| SheprdBackend::new(client, scrollback))
    .map_err(Error::from)
}

#[cfg(not(test))]
fn connect_remote(
    target: Option<&ConnectTarget>,
    scrollback: usize,
) -> Result<SheprdBackend, Error> {
    let Some(target) = target else {
        return Err(Error::NotRemote);
    };
    let script = remote_multiplex_v3_script();
    let mux = match target {
        ConnectTarget::Ssh { target, .. } => {
            let (command, channel) = sheprd_client::shared_script_command(
                target,
                &script,
                sheprd_client::SshLane::Stream,
            )?;
            let lease = channel.map(|ch| Box::new(ch) as Box<dyn std::any::Any + Send + Sync>);
            MuxV3Client::spawn_command_with_lease(command, REMOTE_HELLO_TIMEOUT, lease)
                .map_err(map_remote_mux_error)?
        }
        ConnectTarget::Wsl { distro, .. } => {
            let command = sheprd_client::wsl::script_command(distro, &script)?;
            MuxV3Client::spawn_command(command, REMOTE_HELLO_TIMEOUT)
                .map_err(map_remote_mux_error)?
        }
        #[cfg(feature = "cloud")]
        ConnectTarget::Cloud {
            provider,
            account,
            id,
            ..
        } => {
            let stop = std::sync::atomic::AtomicBool::new(false);
            sheprd_remote::cloud::with_command(*provider, account, id, &stop, |mut command| {
                command.arg(format!(
                    "/bin/sh -c {}",
                    sheprd_client::shell_quote(&script)
                ));
                MuxV3Client::spawn_command(command, REMOTE_HELLO_TIMEOUT)
                    .map_err(map_remote_mux_error)
            })
            .map_err(|error| Error::Bridge(error.into()))??
        }
        ConnectTarget::Local
        | ConnectTarget::Session { .. }
        | ConnectTarget::Socket(_)
        | ConnectTarget::Demo { .. } => return Err(Error::NotRemote),
    };
    let client = DaemonClient::connect_mux_v3(Arc::new(mux), ClientKind::Gui)?;
    Ok(SheprdBackend::new(client, scrollback))
}

impl crate::SheprdWindow {
    /// Whether `host` supports `TerminalBackend::Sheprd` (local on any
    /// desktop OS, or a saved remote host with a command transport).
    pub(crate) fn sheprd_supported_on(&self, host: &Host) -> bool {
        match host {
            Host::Local => true,
            Host::Remote(scope) => self
                .saved_target(scope)
                .is_some_and(super::target_supports_sheprd),
        }
    }

    /// Lazily ensures `host`'s `sheprd-acp daemon` hub is connecting or ready,
    /// respecting retry cooldowns after failures.
    pub(super) fn ensure_sheprd_connected(&mut self, host: &Host) -> bool {
        self.ensure_sheprd_connected_with(host, ConnectMode::Lazy)
    }

    /// Ensures `host`'s `sheprd-acp daemon` hub is connecting or ready for an
    /// explicit user terminal start, retrying immediately even after a prior failure.
    pub(super) fn connect_sheprd_now(&mut self, host: &Host) -> bool {
        self.ensure_sheprd_connected_with(host, ConnectMode::Immediate)
    }

    fn ensure_sheprd_connected_with(&mut self, host: &Host, mode: ConnectMode) -> bool {
        let scrollback = self.config.herdr_2_scrollback;
        match host {
            Host::Local => {
                self.core_terminals.sheprd_hub.ensure_connected(
                    Host::Local,
                    None,
                    scrollback,
                    mode,
                );
                true
            }
            Host::Remote(scope) => {
                let Some(target) = self.saved_target(scope).cloned() else {
                    return false;
                };
                if !super::target_supports_sheprd(&target) {
                    return false;
                }
                // Ensure a `Remote` slot exists for `infos`, `target`, and
                // stale-host cleanup without dialing `herdr-core`.
                self.core_hub(host);
                self.core_terminals.sheprd_hub.ensure_connected(
                    host.clone(),
                    Some(target),
                    scrollback,
                    mode,
                );
                true
            }
        }
    }

    /// Polls local and remote `sheprd-acp daemon` hubs, marks views stale if a
    /// host dropped, drains failed pending `Sheprd` launches, and starts
    /// connecting lazily on demand.
    pub(super) fn poll_sheprd_hub(
        &mut self,
        scrollback: usize,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let mut changed = false;
        self.core_terminals.sheprd_hub.set_scrollback(scrollback);
        for (host, stale_views) in self.core_terminals.sheprd_hub.poll() {
            changed = true;
            if stale_views {
                self.stale_sheprd_views(&host, cx);
            }
            if let Some(error) = self.core_terminals.sheprd_hub.unavailable_error(&host) {
                let (here, others) = std::mem::take(&mut self.core_terminals.wanted)
                    .into_iter()
                    .partition::<std::collections::VecDeque<_>, _>(|wanted| {
                    wanted.host == host && wanted.backend == crate::config::TerminalBackend::Sheprd
                });
                self.core_terminals.wanted = others;
                for wanted in &here {
                    if let Some(tx) = &wanted.notify {
                        let _ = tx.send(Err(error.to_string()));
                        self.forget_unstarted_space(&wanted.purpose, window, cx);
                    }
                }
                if let Some(wanted) = here.into_iter().next() {
                    self.core_unavailable(wanted.purpose, &error, window, cx);
                }
            }
        }
        for host in self.wanted_sheprd_hosts() {
            self.ensure_sheprd_connected(&host);
        }
        changed
    }

    /// Hosts that currently need a `sheprd-acp daemon` connection (strictly
    /// lazy: never dials unrelated hosts).
    fn wanted_sheprd_hosts(&self) -> Vec<Host> {
        let mut hosts = Vec::new();
        let mut push_unique = |host: Host| {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        };
        if self.config.terminal_backend == crate::config::TerminalBackend::Sheprd {
            push_unique(Host::Local);
            if let Some(endpoint) = self.endpoints.get(self.selected_endpoint) {
                let selected = Host::of(&crate::browser::scope(endpoint));
                if selected != Host::Local && self.sheprd_supported_on(&selected) {
                    push_unique(selected);
                }
            }
        }
        for wanted in &self.core_terminals.wanted {
            if wanted.backend == crate::config::TerminalBackend::Sheprd {
                push_unique(wanted.host.clone());
            }
        }
        for shown in self.core_terminals.tabs.values() {
            if shown
                .panes
                .terminals()
                .into_iter()
                .any(sheprd_backend::TerminalId::is_sheprd)
            {
                push_unique(shown.host.clone());
            }
        }
        hosts
    }

    /// Marks every `sheprd-acp daemon` terminal view on `host` as stale when
    /// its daemon connection drops, so each re-attaches once it reconnects.
    fn stale_sheprd_views(&mut self, host: &Host, cx: &mut gpui::Context<Self>) {
        let terminals = &self.core_terminals;
        let fallback = (*host == Host::Local)
            .then(|| match &terminals.fallback {
                super::fallback::Fallback::Shown(_, view)
                    if view.read(cx).terminal().is_sheprd() =>
                {
                    Some(view.clone())
                }
                _ => None,
            })
            .flatten();
        let views: Vec<_> = terminals
            .views
            .iter()
            .filter(|((tab, id), _)| terminals.host_of(*tab) == *host && id.is_sheprd())
            .map(|(_, view)| view.clone())
            .chain(fallback)
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.set_stale(cx));
        }
    }
}
