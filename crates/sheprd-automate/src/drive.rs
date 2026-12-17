//! Which terminals a host's automations drive: Herdr 1 through its command
//! line, herdr-core through its socket, or Sheprd's tmux server. `terminals`
//! in `config.toml` chooses; without it, the terminal backend the Sheprd
//! desktop on this host is set to, so scheduled agents land where the user's
//! own do; without that either, Herdr 1 when it is installed, as Sheprd
//! leaves a user's Herdr 1 sessions where they are, else herdr-core.

use crate::{
    herdr::Herdr, herdr_core::HerdrCore, settings::Settings, sheprd::SheprdDrive, tmux::TmuxDrive,
};
use sheprd_automation::report::Terminals;
use sheprd_backend::TerminalBackend;
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

#[derive(Clone, Debug)]
pub enum Drive {
    Herdr(Herdr),
    HerdrCore(HerdrCore),
    Tmux(TmuxDrive),
    Sheprd(SheprdDrive),
}

impl Drive {
    pub fn new(settings: &Settings) -> Self {
        Self::choose(
            settings,
            desktop_backend(),
            crate::herdr::find().is_absolute(),
        )
    }

    fn choose(
        settings: &Settings,
        desktop: Option<TerminalBackend>,
        herdr_installed: bool,
    ) -> Self {
        let herdr = || Herdr::new(settings.herdr.clone(), settings.herdr_session.clone());
        let core = || HerdrCore::new(settings.herdr_core.clone());
        let chosen = settings.terminals.or(desktop.map(|backend| match backend {
            TerminalBackend::Herdr => Terminals::Herdr,
            TerminalBackend::Core => Terminals::HerdrCore,
            TerminalBackend::Tmux => Terminals::Tmux,
            TerminalBackend::Sheprd => Terminals::Sheprd,
        }));
        match chosen {
            Some(Terminals::Herdr) => Self::Herdr(herdr()),
            Some(Terminals::HerdrCore) => Self::HerdrCore(core()),
            Some(Terminals::Tmux) => Self::Tmux(TmuxDrive::new()),
            Some(Terminals::Sheprd) => Self::Sheprd(SheprdDrive::new()),
            None if settings.herdr.is_some() || herdr_installed => Self::Herdr(herdr()),
            None => Self::HerdrCore(core()),
        }
    }

    /// Takes `next`, the drive the settings choose now, when it drives
    /// other terminals; keeping the current one otherwise keeps its joined
    /// core. Whether the backend changed. Runs already going keep the drive
    /// they started with, and each agent row keeps the backend it ran on.
    pub fn follow(&mut self, next: Self) -> bool {
        if next.terminals() == self.terminals() {
            return false;
        }
        *self = next;
        true
    }

    pub fn terminals(&self) -> Terminals {
        match self {
            Self::Herdr(_) => Terminals::Herdr,
            Self::HerdrCore(_) => Terminals::HerdrCore,
            Self::Tmux(_) => Terminals::Tmux,
            Self::Sheprd(_) => Terminals::Sheprd,
        }
    }

    /// This drive for one step: each Herdr 1 call ends when `stop` is set or
    /// `deadline` passes. herdr-core's, tmux's, and sheprd's steps take the
    /// same limits as an `Until` with every call that can wait (see `steps::execute`).
    pub fn bounded(&self, stop: Arc<AtomicBool>, deadline: Instant) -> Self {
        match self {
            Self::Herdr(herdr) => Self::Herdr(herdr.bounded(stop, deadline)),
            Self::HerdrCore(core) => Self::HerdrCore(core.clone()),
            Self::Tmux(tmux) => Self::Tmux(tmux.clone()),
            Self::Sheprd(sheprd) => Self::Sheprd(sheprd.clone()),
        }
    }
}

/// The terminal backend the Sheprd desktop on this host is set to, read
/// from its settings the way the app reads them: the overrides first, then
/// a personal `config-gpui.toml`, in Sheprd's folder, and in Herdr's older
/// one only when Sheprd's has no settings at all. `None` when the settings
/// the app reads name no backend, or none can be read.
fn desktop_backend() -> Option<TerminalBackend> {
    backend_under(&sheprd_client::local_path::config_root().ok()?)
}

/// [`desktop_backend`] for the configuration root `root`.
fn backend_under(root: &Path) -> Option<TerminalBackend> {
    [
        sheprd_client::local_path::CONFIG_DIR_NAME,
        sheprd_client::local_path::LEGACY_CONFIG_DIR_NAME,
    ]
    .into_iter()
    .find_map(|dir| settings_text(&root.join(dir).join("config-gpui.toml")))
    .and_then(|text| backend_in(&text))
}

/// The backend the settings at `path`, or their overrides, choose.
#[cfg(test)]
fn settings_backend(path: &Path) -> Option<TerminalBackend> {
    backend_in(&settings_text(path)?)
}

/// The settings text the app reads from the folder of `path`: its overrides,
/// else a personal `config-gpui.toml`. A managed file alone reads as empty
/// settings, which still end the search, as they end the app's. `None` when
/// the folder has neither file, so an older folder may be read instead.
fn settings_text(path: &Path) -> Option<String> {
    let read = |path: &Path| sheprd_client::settings_files::read(path).ok().flatten();
    if let Some(overrides) = read(&sheprd_client::settings_files::overrides_path(path)) {
        return Some(overrides);
    }
    let personal = read(path)?;
    Some(
        sheprd_client::settings_files::personal(&personal)
            .unwrap_or_default()
            .to_owned(),
    )
}

/// What `terminal_backend`, or the older `herdr_2_terminals`, says in a
/// settings file, as the app resolves the two. A tmux choice holds even
/// where this build of the app could not run it: the daemon can.
fn backend_in(text: &str) -> Option<TerminalBackend> {
    #[derive(serde::Deserialize)]
    struct Choice {
        terminal_backend: Option<TerminalBackend>,
        herdr_2_terminals: Option<bool>,
    }
    let choice = toml::from_str::<Choice>(text).ok()?;
    choice.terminal_backend.or(choice
        .herdr_2_terminals
        .map(|core| TerminalBackend::selected(None, core, true)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
