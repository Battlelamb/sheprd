//! One MCP gateway per user, shared across chat providers.
mod config;
mod credentials;
mod discovery;
mod error;
mod host;
mod policy;
pub use policy::{Policy, digest, folder_id};
mod process;
pub mod review;
mod upstream;
pub use config::{Auth, Config, Record, Server, Settings, valid_name};
pub use credentials::PendingSignIn;
pub use error::{Error, Result};
pub use host::Host;
mod endpoint;
pub use endpoint::{Connections, Inventory, connections, forward, listen, probe, reconnect};
mod import;
pub use import::{candidates, sourced_candidates};
pub const RECOMMENDED: &[(&str, &str)] = &[
    ("Linear", "https://mcp.linear.app/mcp"),
    ("Notion", "https://mcp.notion.com/mcp"),
];
mod sharing;
pub use sharing::{Broker, Grant, TokenId};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
