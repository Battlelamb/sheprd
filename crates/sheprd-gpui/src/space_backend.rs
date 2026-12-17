//! Choosing which backend (`herdr`, `herdr-core`, or `tmux`) a new Sheprd
//! space runs on: the one the user used last when the host can run it, else
//! the one with the most open spaces, else the configured terminal backend.
use crate::{
    SheprdWindow,
    browser::{Location, Scope, Store, scope},
    core_terminals::{Host, TmuxState, target_supports_tmux},
};
use gpui::App;
use sheprd_backend::{TerminalBackend, TerminalId};
use sheprd_session::Keeper;

const ORDER: [TerminalBackend; 4] = [
    TerminalBackend::Core,
    TerminalBackend::Herdr,
    TerminalBackend::Tmux,
    TerminalBackend::Sheprd,
];

/// Open space counts on a host (or across the window's hosts), one per
/// terminal backend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) herdr: usize,
    pub(crate) core: usize,
    pub(crate) tmux: usize,
    pub(crate) sheprd: usize,
}

impl Counts {
    pub(crate) fn get(self, backend: TerminalBackend) -> usize {
        match backend {
            TerminalBackend::Herdr => self.herdr,
            TerminalBackend::Core => self.core,
            TerminalBackend::Tmux => self.tmux,
            TerminalBackend::Sheprd => self.sheprd,
        }
    }

    pub(crate) fn add(&mut self, backend: TerminalBackend, count: usize) {
        match backend {
            TerminalBackend::Herdr => self.herdr += count,
            TerminalBackend::Core => self.core += count,
            TerminalBackend::Tmux => self.tmux += count,
            TerminalBackend::Sheprd => self.sheprd += count,
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.herdr == 0 && self.core == 0 && self.tmux == 0 && self.sheprd == 0
    }
}

/// Reachability of `sheprd-acp daemon` on a host, keeping transport support
/// separate from confirmed availability so automatic backend selection never
/// picks an unconfirmed remote Sheprd daemon over working `herdr-core`, while
/// explicit requests may dial any supported host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SheprdState {
    /// Supported remote transport, not yet confirmed to run `sheprd-acp` v3.
    #[default]
    Unknown,
    /// Confirmed available (local desktop host, connected `SheprdHub`, or
    /// existing `sheprd-*` tabs on the host).
    Available,
    /// A recent `SheprdHub` connection failed on this host.
    Unavailable,
    /// Structurally unsupported on this host (disabled or no command transport).
    Unsupported,
}

/// Which terminal backends a host can create a space on right now.
///
/// Keeps tmux's and remote Sheprd's unknown reachability separate from a
/// confirmed failure so automatic selection only picks them once the target
/// host is known to run them, while explicit requests may dial any supported
/// transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Availability {
    pub(crate) herdr: bool,
    pub(crate) core: bool,
    pub(crate) tmux: TmuxState,
    pub(crate) sheprd: SheprdState,
}

impl Availability {
    /// Whether `backend` may be chosen automatically without prompting/probing.
    pub(crate) fn supports_auto(self, backend: TerminalBackend) -> bool {
        match backend {
            TerminalBackend::Herdr => self.herdr,
            TerminalBackend::Core => self.core,
            TerminalBackend::Tmux => self.tmux == TmuxState::Available,
            TerminalBackend::Sheprd => self.sheprd == SheprdState::Available,
        }
    }

    /// Whether an explicit request for `backend` may proceed on this host.
    /// Allows retrying tmux or remote Sheprd after a transient failure once the
    /// transport and build support it; refuses only structural unavailability
    /// (`Unsupported`).
    pub(crate) fn supports_explicit(self, backend: TerminalBackend) -> bool {
        match backend {
            TerminalBackend::Herdr => self.herdr,
            TerminalBackend::Core => self.core,
            TerminalBackend::Tmux => self.tmux != TmuxState::Unsupported,
            TerminalBackend::Sheprd => self.sheprd != SheprdState::Unsupported,
        }
    }

    /// Whether an automatic choice would select tmux if the host supports it,
    /// and tmux availability on that host is still unknown.
    pub(crate) fn needs_tmux_probe(
        self,
        explicit: Option<TerminalBackend>,
        last: Option<TerminalBackend>,
        counts: Counts,
        caller: Option<TerminalBackend>,
        configured: TerminalBackend,
    ) -> bool {
        if explicit.is_some() || self.tmux != TmuxState::Unknown {
            return false;
        }
        let optimistic = Self {
            tmux: TmuxState::Available,
            ..self
        };
        pick(None, last, counts, caller, configured, optimistic) == Some(TerminalBackend::Tmux)
    }
}

/// The available backend with the most open spaces, breaking ties by the
/// caller's workspace backend, then the configured terminal backend, then
/// `ORDER`. Returns `None` when no available backend has any open space.
pub(crate) fn most_used(
    counts: Counts,
    caller: Option<TerminalBackend>,
    configured: TerminalBackend,
    available: Availability,
) -> Option<TerminalBackend> {
    let best = ORDER
        .into_iter()
        .filter(|&backend| available.supports_auto(backend))
        .map(|backend| counts.get(backend))
        .max()
        .unwrap_or(0);
    if best == 0 {
        return None;
    }
    let tied =
        |backend: TerminalBackend| available.supports_auto(backend) && counts.get(backend) == best;
    if let Some(caller) = caller.filter(|&backend| tied(backend)) {
        return Some(caller);
    }
    if tied(configured) {
        return Some(configured);
    }
    ORDER.into_iter().find(|&backend| tied(backend))
}

/// Picks the backend for a new space:
/// 1. `explicit`, if requested (returning `None` if unavailable on the host).
/// 2. `last` (what the user last used), if confirmed available.
/// 3. The available backend with the most open spaces (`counts`).
/// 4. `configured` (Settings > Terminal backend), then `caller`, then `ORDER`.
pub(crate) fn pick(
    explicit: Option<TerminalBackend>,
    last: Option<TerminalBackend>,
    counts: Counts,
    caller: Option<TerminalBackend>,
    configured: TerminalBackend,
    available: Availability,
) -> Option<TerminalBackend> {
    if let Some(backend) = explicit {
        return available.supports_explicit(backend).then_some(backend);
    }
    if let Some(last) = last.filter(|&backend| available.supports_auto(backend)) {
        return Some(last);
    }
    if let Some(most) = most_used(counts, caller, configured, available) {
        return Some(most);
    }
    if available.supports_auto(configured) {
        return Some(configured);
    }
    if let Some(caller) = caller.filter(|&backend| available.supports_auto(backend)) {
        return Some(caller);
    }
    ORDER
        .into_iter()
        .find(|&backend| available.supports_auto(backend))
}

fn store_has_tmux_tab(scope: &Scope, cx: &App) -> bool {
    cx.try_global::<Store>().is_some_and(|store| {
        store.tabs().any(|tab| {
            tab.scope == *scope
                && matches!(
                    &tab.location,
                    Some(Location::CoreTerminal { panes, .. })
                        if panes.terminals().into_iter().any(TerminalId::is_tmux)
                )
        })
    })
}

fn store_has_sheprd_tab(scope: &Scope, cx: &App) -> bool {
    cx.try_global::<Store>().is_some_and(|store| {
        store.tabs().any(|tab| {
            tab.scope == *scope
                && matches!(
                    &tab.location,
                    Some(Location::CoreTerminal { panes, .. })
                        if panes.terminals().into_iter().any(TerminalId::is_sheprd)
                )
        })
    })
}

impl SheprdWindow {
    /// Which backends host `index` can create a space on right now.
    pub(crate) fn space_backend_availability(&self, index: usize, cx: &App) -> Availability {
        let Some(endpoint) = self.endpoints.get(index) else {
            return Availability {
                herdr: false,
                core: false,
                tmux: TmuxState::Unsupported,
                sheprd: SheprdState::Unsupported,
            };
        };
        let live = self.live_at(index);
        let herdr = !live.herdr_1_unavailable()
            && live.status.is_connected()
            && live.snapshot.is_some()
            && endpoint.connection.handle.is_some()
            && (endpoint.connection.target.is_remote() || live.local_daemon_peer);
        let scope = scope(endpoint);
        let host = Host::of(&scope);
        let host_enabled = matches!(host, Host::Local) || self.saved_target(&scope).is_some();
        let core = host_enabled && !self.core_terminals.lacks_core(&host);
        let tmux = if !cfg!(feature = "tmux") || !host_enabled {
            TmuxState::Unsupported
        } else if let Host::Remote(ref remote_scope) = host
            && self
                .saved_target(remote_scope)
                .is_none_or(|target| !target_supports_tmux(target))
        {
            TmuxState::Unsupported
        } else {
            match self.core_terminals.tmux_state(&host) {
                TmuxState::Available => TmuxState::Available,
                TmuxState::Unavailable => TmuxState::Unavailable,
                TmuxState::Unsupported => TmuxState::Unsupported,
                TmuxState::Unknown if store_has_tmux_tab(&scope, cx) => TmuxState::Available,
                TmuxState::Unknown => TmuxState::Unknown,
            }
        };
        let sheprd = if !self.sheprd_supported_on(&host) {
            SheprdState::Unsupported
        } else if self.core_terminals.sheprd_connected_on(&host) {
            SheprdState::Available
        } else if self.core_terminals.sheprd_unavailable(&host) {
            SheprdState::Unavailable
        } else if matches!(host, Host::Local)
            || store_has_sheprd_tab(&scope, cx)
            || self.core_terminals.has_sheprd_tab_on(&host)
        {
            SheprdState::Available
        } else {
            SheprdState::Unknown
        };
        Availability {
            herdr,
            core,
            tmux,
            sheprd,
        }
    }

    /// Open spaces by backend on host `index`, falling back to every enabled
    /// host in the window when `index` has no open spaces yet.
    pub(crate) fn space_backend_counts(&self, index: usize, cx: &App) -> Counts {
        let mut counts = self.host_space_counts(index, cx);
        if counts.is_empty() {
            for (other, endpoint) in self.endpoints.iter().enumerate() {
                if other != index && endpoint.enabled {
                    let more = self.host_space_counts(other, cx);
                    counts.herdr += more.herdr;
                    counts.core += more.core;
                    counts.tmux += more.tmux;
                    counts.sheprd += more.sheprd;
                }
            }
        }
        counts
    }

    fn host_space_counts(&self, index: usize, cx: &App) -> Counts {
        let Some(endpoint) = self.endpoints.get(index) else {
            return Counts::default();
        };
        let scope = scope(endpoint);
        let sessions = self.sessions(index);
        let mut counts = Counts::default();
        if let Some(herdr) = &sessions.herdr_1 {
            counts.herdr += herdr.workspaces.len();
        }
        if let Some(core) = &sessions.core {
            for workspace in &core.workspaces {
                let (core_panes, tmux_panes, sheprd_panes) =
                    self.kept_workspace_terminal_counts(index, &workspace.id, cx);
                let max = core_panes.max(tmux_panes).max(sheprd_panes);
                if max == 0 {
                    if let Some(pending) = self.pending_workspace_backend(&scope, &workspace.id) {
                        counts.add(pending, 1);
                    }
                } else {
                    let winners = [
                        (core_panes == max, TerminalBackend::Core),
                        (tmux_panes == max, TerminalBackend::Tmux),
                        (sheprd_panes == max, TerminalBackend::Sheprd),
                    ];
                    if winners.iter().filter(|(won, _)| *won).count() == 1
                        && let Some((_, backend)) = winners.into_iter().find(|(won, _)| *won)
                    {
                        counts.add(backend, 1);
                    }
                }
            }
        }
        counts
    }

    /// Chooses the backend for a new space on host `index`.
    pub(crate) fn space_backend_for(
        &self,
        index: usize,
        explicit: Option<TerminalBackend>,
        caller_workspace: Option<(Keeper, &str)>,
        cx: &App,
    ) -> Option<TerminalBackend> {
        let available = self.space_backend_availability(index, cx);
        let last = crate::worktree_landing::Remembered::space_backend(cx);
        let counts = self.space_backend_counts(index, cx);
        let caller = caller_workspace
            .and_then(|(keeper, id)| self.workspace_single_backend(index, keeper, id, cx));
        pick(
            explicit,
            last,
            counts,
            caller,
            self.config.terminal_backend,
            available,
        )
    }

    /// Whether host `index` should be probed for tmux off the UI thread before
    /// finalizing an automatic backend choice.
    pub(crate) fn space_needs_tmux_probe(
        &self,
        index: usize,
        explicit: Option<TerminalBackend>,
        caller_workspace: Option<(Keeper, &str)>,
        cx: &App,
    ) -> bool {
        let available = self.space_backend_availability(index, cx);
        let last = crate::worktree_landing::Remembered::space_backend(cx);
        let counts = self.space_backend_counts(index, cx);
        let caller = caller_workspace
            .and_then(|(keeper, id)| self.workspace_single_backend(index, keeper, id, cx));
        available.needs_tmux_probe(explicit, last, counts, caller, self.config.terminal_backend)
    }

    /// Records `backend` as the terminal backend last used to create a space
    /// or terminal.
    pub(crate) fn record_space_backend(&self, backend: TerminalBackend, cx: &mut App) {
        crate::worktree_landing::Remembered::record_space_backend(backend, cx);
    }

    /// Records the backend a newly created kept space uses (`sheprd` or `tmux`
    /// when configured, otherwise `herdr-core`).
    pub(crate) fn record_kept_space_backend(&self, cx: &mut App) {
        let backend = match self.config.terminal_backend {
            TerminalBackend::Tmux => TerminalBackend::Tmux,
            TerminalBackend::Sheprd => TerminalBackend::Sheprd,
            TerminalBackend::Core | TerminalBackend::Herdr => TerminalBackend::Core,
        };
        self.record_space_backend(backend, cx);
    }

    /// The most-used backend on host `index` among `available`, if any open
    /// space uses one.
    pub(crate) fn most_used_space_backend(
        &self,
        index: usize,
        caller: Option<TerminalBackend>,
        available: Availability,
        cx: &App,
    ) -> Option<TerminalBackend> {
        let counts = self.space_backend_counts(index, cx);
        most_used(counts, caller, self.config.terminal_backend, available)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
