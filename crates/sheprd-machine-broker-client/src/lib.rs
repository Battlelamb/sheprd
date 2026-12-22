//! Protocol types and blocking local-socket client for `sheprd-machine-broker`.
//!
//! This crate intentionally stays free of GPUI, Tokio, and platform-specific
//! hypervisor crates so external tools (Moltis, ms-hub, menu bar utilities,
//! standalone MCP servers) can lease and drive Sheprd virtual machines with a
//! minimal dependency footprint.

pub mod client;
mod error;
pub mod paths;
pub mod protocol;
pub mod workspace;

pub use client::{Client, LeaseGuard};
pub use error::{Error, Result};
pub use sheprd_machine_protocol as agent;
