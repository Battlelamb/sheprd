//! Blocking client for `sheprd-acp daemon` and its `sheprd_backend` adapter.
//!
//! No GPUI and no Tokio runtime: every method performs blocking I/O on the
//! caller's worker thread, matching `sheprd-core-client` and `sheprd-tmux`.

mod backend;
mod daemon_client;
mod mux_v3;
mod terminal;
mod transport;

pub use backend::{
    SheprdBackend, SheprdChanges, chat_run_state_to_agent_status, record_to_terminal_info,
};
pub use daemon_client::{
    ConnectOptions, CreateChatRequest, DaemonClient, DaemonSubscription, SpawnTerminalRequest,
};
pub use mux_v3::{CHAT_MUX_VERSION_ENV, MuxV3Child, MuxV3Client, MuxV3Stream, OpenTarget};
pub use terminal::SheprdTerminal;
pub use transport::{ByteStream, StreamOpener};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
