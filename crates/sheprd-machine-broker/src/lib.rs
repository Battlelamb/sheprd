//! Shared virtual machine broker for Sheprd, Moltis, ms-hub, menu bar tools,
//! and MCP clients.
//!
//! The broker enforces one exclusive driver lease per machine, priority-ordered
//! waiting (`Human` > `Agent` > `Automation`), immediate human preemption
//! (`take_over`), human emergency disconnect, read-only watchers, disposable
//! copy-on-write image clones, host VM capacity limits, a bounded secret-free
//! audit log, standalone stdio & authenticated Streamable HTTP MCP servers,
//! and per-user background service installation.

pub mod audit;
pub mod auth;
pub mod backend;
pub mod engine;
mod error;
mod history;
pub mod install;
pub mod mcp;
pub mod server;
pub mod service;

pub use auth::{TokenStore, TokenSummary};
#[cfg(target_os = "macos")]
pub use backend::vm_service;
pub use backend::{Backend, BackendMachine, HostBackend};
pub use engine::BrokerEngine;
pub use error::{Error, Result};
pub use mcp::http::{HttpMcpConfig, HttpMcpHandle};
pub use server::ServerHandle;
