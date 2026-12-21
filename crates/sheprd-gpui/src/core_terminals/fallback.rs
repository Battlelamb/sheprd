//! With no Herdr 1 installed, the window's terminal is a herdr-core shell:
//! the user's running core, else the user's `herdr-core`, else the copy
//! bundled beside the app. The shell is named, so every launch comes back
//! to the same one instead of starting another. Only when herdr-core is
//! unavailable too does the window ask the user to install Herdr.

use super::{CoreTerminalView, Host, Start, State, provider::Provider};
use crate::SheprdWindow;
use gpui::{prelude::*, *};
use sheprd_backend::{Backend as _, Role, Size, Spawn, TerminalId, TerminalInfo};
use sheprd_core_client::CoreBackend;
use std::sync::mpsc;

/// The stand-in shell: named, so a later launch finds it again, and in the
/// user's home, as a new Terminal window opens. The core's own folder is `/`
/// when the app was opened from the Finder or the Dock.
pub(super) fn shell_spawn() -> Spawn {
    Spawn {
        cwd: sheprd_client::local_path::home_dir(),
        name: Some(SHELL.to_owned()),
        ..Spawn::default()
    }
}

/// The name of the shell the window shows in place of Herdr 1.
const SHELL: &str = sheprd_session::STAND_IN_SHELL;

/// The id of a shell the core refused as already running, so the window shows
/// the one an earlier launch left: its address, as the core lists it.
fn reused(backend: &CoreBackend) -> sheprd_core_client::Result<TerminalId> {
    // A list that fails leaves the name, which the core resolves as it did
    // before; only the address is an improvement.
    let listed = backend.terminals().unwrap_or_default();
    reused_id(&listed).map_err(sheprd_core_client::Error::from)
}

/// Which id the window holds for a shell it reused: the address the core
/// lists it under, else the name it asked for. Everything that acts on the
/// shell's pane — a note's delivery, a system notification, an editor ask —
/// matches its id against the core's addresses, so a name leaves the shell's
/// agent unreachable through all of them; the name stays only as the fallback
/// for a shell that ended between the refusal and the list.
pub(super) fn reused_id(listed: &[TerminalInfo]) -> sheprd_backend::Result<TerminalId> {
    match listed
        .iter()
        .find(|info| info.name.as_deref() == Some(SHELL))
    {
        Some(info) => Ok(info.id.clone()),
        None => TerminalId::new(SHELL),
    }
}

#[derive(Default)]
pub(crate) enum Fallback {
    #[default]
    Off,
    /// The shell starting, or found by name, and the link to the core its
    /// start restarted or found restarted (`super::heal`).
    Starting(mpsc::Receiver<(Result<TerminalId, super::Error>, Option<CoreBackend>)>),
    Retry(std::time::Instant),
    Shown(TerminalId, Entity<CoreTerminalView>),
}

impl super::CoreTerminals {
    /// The address of the shell shown in place of Herdr 1, such as `t3`,
    /// once herdr-core has listed it.
    pub(crate) fn fallback_terminal(&self) -> Option<&TerminalId> {
        match &self.fallback {
            Fallback::Shown(id, _) => Some(self.infos.named(id).map_or(id, |info| &info.id)),
            _ => None,
        }
    }

    /// What in this window holds herdr-core `terminal`, for control
    /// requests from it: a tab whose panes hold it, or the shell shown in
    /// place of Herdr 1.
    pub(crate) fn holder(&self, terminal: &TerminalId) -> Option<Holder> {
        Holder::of(self.tab_of(terminal), self.fallback_terminal(), terminal)
    }
}

impl SheprdWindow {
    /// Takes up the saved tab whose panes hold this computer's herdr-core
    /// `terminal`, as showing its workspace would, without showing it, so a
    /// control request from that terminal is recognised whatever the window
    /// shows. Tabs are read lazily when their workspace is shown, so a
    /// window that never showed the caller's workspace, or a window opened
    /// since, does not know it yet. Whether the window holds `terminal` now.
    pub(crate) fn adopt_core_terminal(&mut self, terminal: &str, cx: &App) -> bool {
        let Ok(terminal) = TerminalId::new(terminal) else {
            return false;
        };
        if self.core_terminals.holder(&terminal).is_some() {
            return true;
        }
        let Some(store) = cx.try_global::<crate::browser::Store>() else {
            return false;
        };
        let found = store.tabs().find_map(|tab| {
            if Host::of(&tab.scope) != Host::Local
                || !self
                    .endpoints
                    .iter()
                    .any(|endpoint| crate::browser::scope(endpoint) == tab.scope)
            {
                return None;
            }
            let mut restored = super::TabPanes::restore(Host::Local, tab.location.as_ref()?)?;
            if !restored.holds_chats() || !restored.panes.contains(&terminal) {
                return None;
            }
            restored.saved = tab.location.clone();
            restored.workspace = Some((tab.scope.clone(), tab.workspace_id.clone()));
            Some((tab.id, restored))
        });
        let Some((tab, restored)) = found else {
            return false;
        };
        self.core_terminals.tabs.insert(tab, restored);
        true
    }
}

/// What holds the herdr-core terminal a control request comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holder {
    /// The shell shown in place of Herdr 1, in its stand-in workspace.
    Fallback,
    Tab(crate::browser::TabId),
}

impl Holder {
    pub(super) fn of(
        tab: Option<crate::browser::TabId>,
        fallback: Option<&TerminalId>,
        terminal: &TerminalId,
    ) -> Option<Self> {
        tab.map(Self::Tab)
            .or_else(|| (fallback == Some(terminal)).then_some(Self::Fallback))
    }
}

impl SheprdWindow {
    /// Runs every tick: while Herdr 1 is missing, connects and shows the
    /// shell; once Herdr 1 answers again, gives the window back to it.
    pub(super) fn poll_core_fallback(&mut self, cx: &mut Context<Self>) {
        if !self.live.missing_installation {
            if !matches!(self.core_terminals.fallback, Fallback::Off) {
                self.core_terminals.fallback = Fallback::Off;
                cx.notify();
            }
            return;
        }
        if !matches!(
            self.config.terminal_backend,
            crate::config::TerminalBackend::Tmux | crate::config::TerminalBackend::Sheprd
        ) && matches!(
            self.core_terminals.fallback,
            Fallback::Off | Fallback::Retry(_)
        ) {
            self.core_terminals.hub.connect(Start::IfMissing);
        } else if self.config.terminal_backend == crate::config::TerminalBackend::Sheprd
            && matches!(
                self.core_terminals.fallback,
                Fallback::Off | Fallback::Retry(_)
            )
        {
            self.ensure_sheprd_connected(&Host::Local);
        }
        // The shell belongs to the default workspace: once the user closes
        // it, the shell ends with it and none starts again until the app
        // keeps that workspace anew.
        let kept = self.default_workspace_kept(cx);
        match &self.core_terminals.fallback {
            Fallback::Off if kept => self.start_fallback_shell(),
            Fallback::Retry(when) if when.elapsed() >= std::time::Duration::from_secs(10) => {
                self.core_terminals.fallback = Fallback::Off
            }
            Fallback::Retry(_) | Fallback::Off => {}
            Fallback::Starting(found) => match found.try_recv() {
                Ok((found, replaced)) => {
                    // The start restarted the core, or found it restarted:
                    // take its link to the new core in place of the window's
                    // to the old one, then show, end, or report as usual.
                    if let Some(core) = replaced {
                        self.adopt_local_core(core, cx);
                    }
                    self.fallback_shell_started(found, kept, cx);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.core_terminals.fallback = Fallback::Off
                }
            },
            Fallback::Shown(_, view) if !kept => {
                self.end_core_terminal(&Host::Local, view.read(cx).terminal().clone());
                self.core_terminals.fallback = Fallback::Off;
                cx.notify();
            }
            Fallback::Shown(..) => {}
        }
    }

    fn fallback_shell_started(
        &mut self,
        found: Result<TerminalId, super::Error>,
        kept: bool,
        cx: &mut Context<Self>,
    ) {
        match found {
            Ok(terminal) if !kept => {
                self.end_core_terminal(&Host::Local, terminal);
                self.core_terminals.fallback = Fallback::Off;
            }
            Ok(terminal) => self.show_fallback_shell(terminal, cx),
            Err(error) => {
                self.show_start_failure(&error, cx);
                self.core_terminals.fallback = Fallback::Retry(std::time::Instant::now());
            }
        }
    }

    fn start_fallback_shell(&mut self) {
        let Some(mut backend) = self.core_terminals.provider(
            &Host::Local,
            self.config.terminal_backend,
            self.config.herdr_2_scrollback,
        ) else {
            return;
        };
        let (send, receive) = mpsc::sync_channel(1);
        let spawn = shell_spawn();
        let spawned = std::thread::Builder::new()
            .name("herdr-core-shell".into())
            .spawn(move || {
                let (spawned, replaced) = super::heal::spawn(&mut backend, &Host::Local, &spawn);
                let found = match (&backend, spawned) {
                    (_, Ok(info)) => Ok(info.id),
                    // An earlier launch's shell still runs: show it again.
                    (
                        Provider::Core(core),
                        Err(super::Error::Core(sheprd_core_client::Error::Refused {
                            kind: Some(kind),
                            ..
                        })),
                    ) if kind == "name_taken" => reused(core).map_err(Into::into),
                    #[cfg(feature = "tmux")]
                    (_, Err(super::Error::Tmux(sheprd_tmux::Error::NameTaken))) => {
                        sheprd_tmux::Tmux::named_id(SHELL).map_err(Into::into)
                    }
                    (_, Err(error)) => Err(error),
                };
                let _ = send.send((found, replaced));
            });
        if spawned.is_ok() {
            self.core_terminals.fallback = Fallback::Starting(receive);
        }
    }

    fn show_fallback_shell(&mut self, terminal: TerminalId, cx: &mut Context<Self>) {
        let (Some(backend), Ok(size)) = (
            self.core_terminals
                .owner(&Host::Local, &terminal, self.config.herdr_2_scrollback),
            Size::new(80, 24),
        ) else {
            self.core_terminals.fallback = Fallback::Off;
            return;
        };
        let link = match backend.link(terminal.clone(), size, Role::Active) {
            Ok(link) => link,
            Err(error) => {
                tracing::warn!(%error, "Could not start a herdr-core terminal worker");
                self.core_terminals.fallback = Fallback::Off;
                return;
            }
        };
        let (look, painter) = (self.core_look(), self.painter.clone());
        let to_window =
            super::asks::window_call(cx, Host::Local, Some(sheprd_client::ConnectTarget::Local));
        let view = cx.new(|cx| {
            CoreTerminalView::new(terminal.clone(), link, look, painter, false, cx)
                .with_window(to_window)
        });
        self.core_terminals.fallback = Fallback::Shown(terminal, view);
        cx.notify();
    }

    /// The shell shown in place of Herdr 1's terminal, while it is.
    /// The terminal of the shell shown in place of Herdr 1.
    pub(super) fn core_fallback_terminal(&self, cx: &App) -> Option<TerminalId> {
        Some(self.core_fallback_view()?.read(cx).terminal().clone())
    }

    pub(crate) fn core_fallback_view(&self) -> Option<Entity<CoreTerminalView>> {
        match &self.core_terminals.fallback {
            Fallback::Shown(_, view) => Some(view.clone()),
            _ => None,
        }
    }

    /// The shell shown in place of Herdr 1's terminal, marked as drawn in
    /// this frame.
    pub(crate) fn draw_core_fallback(&mut self) -> Option<AnyElement> {
        let view = self.core_fallback_view()?;
        self.core_terminals.draw(&view);
        Some(view.into_any_element())
    }

    /// Whether the window should still ask the user to install Herdr: only
    /// once herdr-core is known to be unavailable as well.
    pub(crate) fn needs_herdr_install(&self) -> bool {
        !matches!(
            self.config.terminal_backend,
            crate::config::TerminalBackend::Tmux | crate::config::TerminalBackend::Sheprd
        ) && matches!(self.core_terminals.hub.state(), State::Unavailable(_))
    }
}
