#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("Could not answer from the terminal's history")]
    Answer,
    #[error(transparent)]
    Bridge(#[from] sheprd_client::Error),
    #[error(transparent)]
    Core(#[from] sheprd_core_client::Error),
    #[error(transparent)]
    Daemon(#[from] sheprd_daemon::Error),
    #[error("Could not save the terminal's history for the editor")]
    EditFile(#[source] std::io::Error),
    #[error("Could not read the terminal's history")]
    History(#[source] std::sync::Arc<dyn std::error::Error + Send + Sync>),
    #[error("The selected text moved before it was read")]
    Moved,
    #[error("This build has no herdr-core beside it; install herdr-core from releases.herdr.dev")]
    NotBundled,
    /// A remote core was asked of a target on this computer.
    #[error("This host is on this computer")]
    NotRemote,
    #[cfg(feature = "rex")]
    #[error(transparent)]
    Rex(#[from] sheprd_rex::Error),
    /// Remote host has no `sheprd-acp` supporting `multiplex` v3.
    #[error(
        "This remote host has no sheprd-acp supporting multiplex v3; install or update sheprd-acp there to use the Sheprd daemon"
    )]
    SheprdRemoteUnavailable,
    /// Remote host's `sheprd-acp` greeted with an older multiplex protocol version.
    #[error(
        "This remote host's sheprd-acp speaks multiplex v{version} (v3 required); update sheprd-acp there to use the Sheprd daemon"
    )]
    SheprdUnsupportedMultiplex { version: u32 },
    /// The core's executable was replaced while it ran, so it starts no
    /// terminals; the app restarts only this computer's.
    #[error(
        "Herdr 2 was updated or rebuilt while it ran and cannot start terminals until it restarts. Run `herdr-core server restart` on that computer (running programs keep running), then try again"
    )]
    StaleCore(#[source] Box<Error>),
    /// This computer's core was stale and restarting it failed.
    #[error(
        "Herdr 2 was updated or rebuilt while it ran, and restarting it failed: {0}. Run `herdr-core server restart` (running programs keep running), then try again"
    )]
    StaleCoreRestart(#[source] Box<Error>),
    #[cfg(feature = "tmux")]
    #[error(transparent)]
    Tmux(#[from] sheprd_tmux::Error),
    #[error("Could not start a worker for the terminal: {0}")]
    Worker(#[source] std::io::Error),
    // keep-sorted end
}

impl Error {
    /// Whether the core starts no terminals because its executable was
    /// replaced while it ran (`sheprd_core_client::Error::stale_core`).
    pub(crate) fn stale_core(&self) -> bool {
        matches!(self, Self::Core(error) if error.stale_core())
    }

    /// Whether the host has no herdr-core installed, so its tabs stay with
    /// its Herdr until one is.
    pub(crate) fn core_missing(&self) -> bool {
        let Self::Bridge(error) = self else {
            return false;
        };
        let missing = |error: &sheprd_client::Error| {
            matches!(
                error,
                sheprd_client::Error::CoreBridge(sheprd_client::core_bridge::Error::Missing)
            )
        };
        match error {
            // A cloud connector reports through `io::Error`.
            sheprd_client::Error::Io(io) => io
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<sheprd_client::Error>())
                .is_some_and(missing),
            error => missing(error),
        }
    }
}
