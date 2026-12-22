//! Sizing a terminal to a phone: a direct attach to the pane's terminal,
//! which Herdr resizes to the attach's size for as long as it is held. A
//! Herdr 2 terminal is held through its shared screen instead, and a tmux
//! terminal through a control client of its own.

use super::{ApiMethod, Error, Hub, Result};
use serde_json::json;
use sheprd_backend::TerminalBackend;
use sheprd_client::{TerminalAttach, terminal_attach};
use std::{sync::Arc, time::Duration};

/// How long a refused attach waits before its one retry: the attach a
/// view just dropped may still be detaching.
const RETRY: Duration = Duration::from_millis(250);

/// A terminal held at a phone's size until dropped. Dropping one waits on
/// the daemon, so drop it off the async threads.
pub(crate) enum TermHold {
    Core(Arc<super::core::Hold>),
    Herdr(TerminalAttach),
    Sheprd(super::sheprd::Hold),
    #[cfg(feature = "tmux")]
    Tmux(super::tmux::Hold),
}

impl TermHold {
    /// Whether it still holds the terminal, so a resize can reuse it.
    pub(crate) fn is_attached(&self) -> bool {
        match self {
            // A recovered stream's new screen does not hold it yet.
            Self::Core(hold) => hold.is_held(),
            Self::Herdr(attach) => attach.is_attached(),
            Self::Sheprd(hold) => hold.is_attached(),
            #[cfg(feature = "tmux")]
            Self::Tmux(hold) => hold.is_attached(),
        }
    }

    /// Holds the terminal at a new size; false when it no longer can.
    pub(crate) async fn resize(&self, cols: u16, rows: u16) -> bool {
        match self {
            Self::Core(hold) => {
                let hold = hold.clone();
                tokio::task::spawn_blocking(move || hold.resize(cols, rows).is_ok())
                    .await
                    .unwrap_or(false)
            }
            Self::Herdr(attach) => attach.resize(cols, rows).is_ok(),
            Self::Sheprd(hold) => hold.resize(cols, rows),
            #[cfg(feature = "tmux")]
            Self::Tmux(hold) => hold.resize(cols, rows),
        }
    }

    /// Herdr 1's attach, which scrolls the terminal; a Herdr 2 or tmux
    /// view scrolls its own reads.
    pub(crate) fn attach(&self) -> Option<&TerminalAttach> {
        match self {
            Self::Herdr(attach) => Some(attach),
            _ => None,
        }
    }
}

impl Hub {
    /// Whether `pane` is a Herdr 2 terminal's.
    pub(crate) fn is_core_pane(pane: &str) -> bool {
        super::core::owns(&json!({"pane_id": pane}))
    }

    /// Whether `pane` names a terminal whose screen its backend can read: a
    /// Sheprd chat, a malformed id, or a tmux pane without tmux support
    /// names none.
    pub(crate) fn reads_screens(pane: &str) -> bool {
        match super::pane_backend(pane) {
            TerminalBackend::Core | TerminalBackend::Herdr => true,
            TerminalBackend::Sheprd => super::sheprd::parse_terminal_pane(pane).is_ok(),
            #[cfg(feature = "tmux")]
            TerminalBackend::Tmux => super::tmux::terminal_id(pane).is_some(),
            #[cfg(not(feature = "tmux"))]
            TerminalBackend::Tmux => false,
        }
    }

    /// Turns the wheel for the program a Herdr 2 `pane` runs, as Herdr 1
    /// routes a phone's scroll; false when it reads none, and the view
    /// scrolls the pane's history instead.
    pub(crate) async fn wheel(&self, pane: &str, lines: i32) -> Result<bool> {
        let core = self.core.clone().ok_or(super::core::Error::Disconnected)?;
        let pane = pane.to_owned();
        tokio::task::spawn_blocking(move || core.wheel(&pane, lines))
            .await
            .map_err(|_| super::core::Error::Disconnected)?
    }

    /// Watches a Herdr 2 `pane` as raw output, its first paint holding
    /// `history` lines ([`core::Source::observe`](super::core::Source)).
    /// Herdr 1, tmux, and Sheprd terminals are read as screens instead.
    pub(crate) async fn observe_terminal(
        &self,
        pane: &str,
        history: u32,
    ) -> Result<sheprd_core_client::Attachment> {
        if !Self::is_core_pane(pane) {
            return Err(Error::Response);
        }
        let core = self.core.clone().ok_or(super::core::Error::Disconnected)?;
        let pane = pane.to_owned();
        tokio::task::spawn_blocking(move || core.observe(&pane, history))
            .await
            .map_err(|_| super::core::Error::Disconnected)?
    }

    /// Holds `pane`'s terminal at `cols` by `rows` until the hold is
    /// dropped. Never takes a Herdr 1 terminal from another direct client;
    /// a Herdr 2 terminal goes back to its previous driver's size.
    pub(crate) async fn attach_terminal(
        &self,
        pane: &str,
        cols: u16,
        rows: u16,
    ) -> Result<TermHold> {
        if Self::is_core_pane(pane) {
            let core = self.core.clone().ok_or(super::core::Error::Disconnected)?;
            let pane = pane.to_owned();
            let hold = tokio::task::spawn_blocking(move || core.hold(&pane, cols, rows))
                .await
                .map_err(|_| super::core::Error::Disconnected)??;
            return Ok(TermHold::Core(Arc::new(hold)));
        }
        if super::pane_backend(pane) == TerminalBackend::Sheprd {
            let pane = pane.to_owned();
            let hold =
                tokio::task::spawn_blocking(move || super::sheprd::Hold::open(&pane, cols, rows))
                    .await
                    .map_err(|_| Error::NotConnected)??;
            return Ok(TermHold::Sheprd(hold));
        }
        #[cfg(feature = "tmux")]
        if super::pane_backend(pane) == TerminalBackend::Tmux {
            let (tmux, pane) = (self.tmux.clone(), pane.to_owned());
            let hold = tokio::task::spawn_blocking(move || {
                super::tmux::Hold::open(&tmux, &pane, cols, rows)
            })
            .await
            .map_err(|_| Error::NotConnected)??;
            return Ok(TermHold::Tmux(hold));
        }
        // A named session's pane is asked of, and attached on, its socket.
        let (api, pane) = match self.session_for(ApiMethod::PaneGet, &json!({ "pane_id": pane }))? {
            Some((session, params)) => (
                session.api.clone(),
                params["pane_id"].as_str().unwrap_or_default().to_owned(),
            ),
            None => (self.api.clone(), pane.to_owned()),
        };
        let answer = api
            .call(ApiMethod::PaneGet, json!({ "pane_id": pane }))
            .await?;
        let terminal = answer["pane"]["terminal_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or(Error::Response)?
            .to_owned();
        let target = api.target();
        let open = move || TerminalAttach::open(&target, &terminal, cols, rows);
        let mut attempts = 0;
        loop {
            attempts += 1;
            let attempt = open.clone();
            let result = tokio::task::spawn_blocking(attempt)
                .await
                .map_err(|_| Error::NotConnected)?;
            match result {
                Err(sheprd_client::Error::TerminalAttach(terminal_attach::Error::Refused(_)))
                    if attempts == 1 =>
                {
                    tokio::time::sleep(RETRY).await;
                }
                result => return Ok(TermHold::Herdr(result?)),
            }
        }
    }
}
