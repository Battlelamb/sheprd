//! Off-UI-thread connector for the local `sheprd-acp daemon` backend.

use std::{
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

use sheprd_chat_protocol::ClientKind;
use sheprd_daemon::client::{ConnectOptions, DaemonClient, SheprdBackend};

use super::Error;

const RETRY_COOLDOWN: Duration = Duration::from_secs(3);

/// Lifecycle of this computer's connection to `sheprd-acp daemon`.
#[derive(Default)]
pub(super) enum SheprdHubState {
    #[default]
    Idle,
    Connecting(Receiver<Result<SheprdBackend, Error>>),
    Ready(SheprdBackend),
    Unavailable(Arc<Error>, Instant),
}

/// Manages the background connection to `sheprd-acp daemon` without ever
/// blocking the GPUI UI thread.
#[derive(Default)]
pub(super) struct SheprdHub {
    state: SheprdHubState,
    scrollback: usize,
}

impl SheprdHub {
    pub(super) fn backend(&self) -> Option<&SheprdBackend> {
        match &self.state {
            SheprdHubState::Ready(backend) if backend.client().is_connected() => Some(backend),
            _ => None,
        }
    }

    pub(super) fn is_ready(&self) -> bool {
        matches!(self.state, SheprdHubState::Ready(_))
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        matches!(self.state, SheprdHubState::Idle)
    }

    pub(super) fn unavailable_error(&self) -> Option<Arc<Error>> {
        match &self.state {
            SheprdHubState::Unavailable(error, _) => Some(Arc::clone(error)),
            _ => None,
        }
    }

    pub(super) fn set_scrollback(&mut self, scrollback: usize) {
        self.scrollback = scrollback;
        if let SheprdHubState::Ready(backend) = &mut self.state {
            backend.set_scrollback(scrollback);
        }
    }

    /// Starts connecting to the local `sheprd-acp daemon` on a worker thread if
    /// idle, disconnected, or past a previous failure's cooldown.
    pub(super) fn ensure_connected(&mut self, scrollback: usize) {
        self.scrollback = scrollback;
        let should_connect = match &self.state {
            SheprdHubState::Idle => true,
            SheprdHubState::Connecting(_) => false,
            SheprdHubState::Ready(backend) => !backend.client().is_connected(),
            SheprdHubState::Unavailable(_, at) => at.elapsed() >= RETRY_COOLDOWN,
        };
        if !should_connect {
            return;
        }
        let (tx, rx) = sync_channel(1);
        let started = std::thread::Builder::new()
            .name("sheprd-daemon-connect".into())
            .spawn(move || {
                let result = DaemonClient::connect_default(ConnectOptions {
                    client: ClientKind::Gui,
                    auto_start: true,
                    ..ConnectOptions::default()
                })
                .map(|client| SheprdBackend::new(client, scrollback))
                .map_err(Error::from);
                let _ = tx.send(result);
            });
        match started {
            Ok(_) => self.state = SheprdHubState::Connecting(rx),
            Err(error) => {
                self.state =
                    SheprdHubState::Unavailable(Arc::new(Error::Worker(error)), Instant::now());
            }
        }
    }

    /// Drains any finished background connection attempt and notices drops.
    /// Returns `true` when readiness changed.
    pub(super) fn poll(&mut self) -> bool {
        match &self.state {
            SheprdHubState::Ready(backend) if !backend.client().is_connected() => {
                self.state = SheprdHubState::Idle;
                return true;
            }
            SheprdHubState::Connecting(rx) => match rx.try_recv() {
                Ok(Ok(backend)) => {
                    self.state = SheprdHubState::Ready(backend);
                    return true;
                }
                Ok(Err(error)) => {
                    self.state = SheprdHubState::Unavailable(Arc::new(error), Instant::now());
                    return true;
                }
                Err(TryRecvError::Disconnected) => {
                    self.state = SheprdHubState::Unavailable(
                        Arc::new(Error::Daemon(sheprd_daemon::Error::Disconnected)),
                        Instant::now(),
                    );
                    return true;
                }
                Err(TryRecvError::Empty) => {}
            },
            _ => {}
        }
        false
    }
}

impl crate::SheprdWindow {
    /// Polls the local `sheprd-acp daemon` hub, marks views stale if it dropped,
    /// drains failed pending `Sheprd` launches, and starts connecting on demand.
    pub(super) fn poll_sheprd_hub(
        &mut self,
        scrollback: usize,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let mut changed = false;
        let wants_sheprd = cfg!(unix)
            && (self.config.terminal_backend == crate::config::TerminalBackend::Sheprd
                || self.core_terminals.wanted.iter().any(|w| {
                    w.host == super::Host::Local
                        && w.backend == crate::config::TerminalBackend::Sheprd
                })
                || self.core_terminals.tabs.values().any(|shown| {
                    shown.host == super::Host::Local
                        && shown
                            .panes
                            .terminals()
                            .into_iter()
                            .any(sheprd_backend::TerminalId::is_sheprd)
                }));
        self.core_terminals.sheprd_hub.set_scrollback(scrollback);
        let sheprd_was_ready = self.core_terminals.sheprd_hub.is_ready();
        if self.core_terminals.sheprd_hub.poll() {
            changed = true;
            if sheprd_was_ready
                && self
                    .core_terminals
                    .sheprd_backend_of(&super::Host::Local)
                    .is_none()
            {
                self.stale_sheprd_views(cx);
            }
            if let Some(error) = self.core_terminals.sheprd_hub.unavailable_error() {
                let (here, others) = std::mem::take(&mut self.core_terminals.wanted)
                    .into_iter()
                    .partition::<std::collections::VecDeque<_>, _>(|wanted| {
                    wanted.host == super::Host::Local
                        && wanted.backend == crate::config::TerminalBackend::Sheprd
                });
                self.core_terminals.wanted = others;
                for wanted in &here {
                    if let Some(tx) = &wanted.notify {
                        let _ = tx.send(Err(error.to_string()));
                    }
                }
                if let Some(wanted) = here.into_iter().next() {
                    self.core_unavailable(wanted.purpose, &error, window, cx);
                }
            }
        }
        if wants_sheprd {
            self.core_terminals.sheprd_hub.ensure_connected(scrollback);
        }
        changed
    }

    /// Marks every local `sheprd-acp daemon` terminal view as stale when the
    /// daemon connection drops, so each re-attaches once the daemon reconnects.
    fn stale_sheprd_views(&mut self, cx: &mut gpui::Context<Self>) {
        let terminals = &self.core_terminals;
        let fallback = match &terminals.fallback {
            super::fallback::Fallback::Shown(_, view) if view.read(cx).terminal().is_sheprd() => {
                Some(view.clone())
            }
            _ => None,
        };
        let views: Vec<_> = terminals
            .views
            .iter()
            .filter(|((tab, id), _)| {
                terminals.host_of(*tab) == super::Host::Local && id.is_sheprd()
            })
            .map(|(_, view)| view.clone())
            .chain(fallback)
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.set_stale(cx));
        }
    }
}
