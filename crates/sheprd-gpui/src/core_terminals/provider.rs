//! Select once at creation. Restore, mirror, relink, and close always use the
//! saved terminal's identity, even after the preference changes.
use super::{CoreTerminals, Error, Host, worker};
use crate::config::TerminalBackend;
use sheprd_backend::{Backend, Role, Size, Spawn, TerminalId, TerminalInfo};
use sheprd_core_client::CoreBackend;
use sheprd_daemon::client::SheprdBackend;
#[cfg(feature = "rex")]
use sheprd_rex::RexBackend;
#[cfg(feature = "tmux")]
use sheprd_tmux::Tmux;

#[derive(Clone)]
pub(super) enum Provider {
    Core(CoreBackend),
    #[cfg(feature = "rex")]
    Rex(RexBackend),
    Sheprd(SheprdBackend),
    #[cfg(feature = "tmux")]
    Tmux(Tmux),
}

impl CoreTerminals {
    #[cfg(feature = "tmux")]
    pub(super) fn tmux_on(&self, host: &Host, scrollback: usize) -> Option<Provider> {
        let tmux = Tmux::new(scrollback);
        match host {
            Host::Local => Some(tmux),
            Host::Remote(scope) => sheprd_remote::tmux::on_host(tmux, self.remote_target(scope)?),
        }
        .map(Provider::Tmux)
    }

    #[cfg(not(feature = "tmux"))]
    pub(super) fn tmux_on(&self, _host: &Host, _scrollback: usize) -> Option<Provider> {
        None
    }

    pub(super) fn provider(
        &self,
        host: &Host,
        backend: TerminalBackend,
        scrollback: usize,
    ) -> Option<Provider> {
        match backend {
            TerminalBackend::Sheprd => self.sheprd_backend_of(host).cloned().map(Provider::Sheprd),
            TerminalBackend::Tmux => self.tmux_on(host, scrollback),
            TerminalBackend::Core | TerminalBackend::Herdr => {
                self.backend_of(host).cloned().map(Provider::Core)
            }
        }
    }

    #[cfg(feature = "rex")]
    pub(super) fn rex_on(&self, host: &Host, scrollback: usize) -> Option<Provider> {
        match host {
            Host::Local => RexBackend::discover(scrollback).map(Provider::Rex),
            Host::Remote(_) => None,
        }
    }

    #[cfg(not(feature = "rex"))]
    pub(super) fn rex_on(&self, _host: &Host, _scrollback: usize) -> Option<Provider> {
        None
    }

    pub(super) fn owner(
        &self,
        host: &Host,
        id: &TerminalId,
        scrollback: usize,
    ) -> Option<Provider> {
        if id.is_rex() {
            return self.rex_on(host, scrollback);
        }
        self.provider(host, TerminalBackend::owner(id), scrollback)
    }
}

impl Provider {
    pub(super) fn terminals(&self) -> Result<Vec<TerminalInfo>, Error> {
        match self {
            Self::Core(core) => Ok(core.terminals()?),
            #[cfg(feature = "rex")]
            Self::Rex(rex) => Ok(rex.terminals()?),
            Self::Sheprd(sheprd) => Ok(sheprd.terminals()?),
            #[cfg(feature = "tmux")]
            Self::Tmux(tmux) => Ok(tmux.terminals()?),
        }
    }

    /// Saves the folder each running tmux shell in `listed` moved to since it
    /// was `seen`, so a new host boot reopens it there. Off the UI thread.
    pub(super) fn keep_folders(
        &self,
        listed: &[TerminalInfo],
        seen: &std::collections::HashMap<TerminalId, Option<std::path::PathBuf>>,
    ) {
        #[cfg(feature = "tmux")]
        if let Self::Tmux(tmux) = self {
            let moved = listed.iter().filter(|info| {
                info.cwd.is_some()
                    && info.state == sheprd_backend::RunState::Running
                    && seen.get(&info.id) != Some(&info.cwd)
            });
            for info in moved {
                if let Err(error) = tmux.keep_cwd(info) {
                    tracing::debug!(%error, "Could not save a tmux shell's folder");
                }
            }
        }
        #[cfg(not(feature = "tmux"))]
        let _ = (listed, seen);
    }

    pub(super) fn spawn(&self, spawn: &Spawn) -> Result<TerminalInfo, Error> {
        match self {
            Self::Core(core) => Ok(core.spawn(spawn)?),
            #[cfg(feature = "rex")]
            Self::Rex(rex) => Ok(rex.spawn(spawn)?),
            Self::Sheprd(sheprd) => Ok(sheprd.spawn(spawn)?),
            #[cfg(feature = "tmux")]
            Self::Tmux(tmux) => Ok(tmux.spawn(spawn)?),
        }
    }

    pub(super) fn link(
        self,
        id: TerminalId,
        size: Size,
        role: Role,
    ) -> std::io::Result<worker::Link> {
        match self {
            Self::Core(core) => worker::spawn(core, id, size, role),
            #[cfg(feature = "rex")]
            Self::Rex(rex) => worker::spawn(rex, id, size, role),
            Self::Sheprd(sheprd) => worker::spawn(sheprd, id, size, role),
            #[cfg(feature = "tmux")]
            Self::Tmux(tmux) => worker::spawn(tmux, id, size, role),
        }
    }

    pub(super) fn kill(&self, id: &TerminalId) -> Result<(), Error> {
        match self {
            Self::Core(core) => Ok(core.kill(id)?),
            #[cfg(feature = "rex")]
            Self::Rex(rex) => Ok(rex.kill(id)?),
            Self::Sheprd(sheprd) => Ok(sheprd.kill(id)?),
            #[cfg(feature = "tmux")]
            Self::Tmux(tmux) => Ok(tmux.kill(id)?),
        }
    }
}
