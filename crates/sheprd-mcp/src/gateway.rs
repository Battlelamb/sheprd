//! One MCP gateway per user, shared across chat providers.
mod config;
mod credentials;
mod discovery;
mod error;
mod host;
mod process;
mod upstream;
pub use config::{Auth, Config, Record, Server, Settings, valid_name};
pub use credentials::PendingSignIn;
pub use error::{Error, Result};
pub use host::Host;
mod endpoint;
pub use endpoint::{Connections, connections, forward, listen, probe};
mod import;
pub use import::candidates;
mod sharing;
pub use sharing::{Broker, Grant, TokenId};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
