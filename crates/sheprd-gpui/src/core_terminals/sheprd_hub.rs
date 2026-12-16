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
