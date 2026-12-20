//! Shared virtual machine broker for Sheprd, Moltis, ms-hub, menu bar tools,
//! and MCP clients.
//!
//! The broker enforces one exclusive driver lease per machine, priority-ordered
//! waiting (`Human` > `Agent` > `Automation`), immediate human preemption
//! (`take_over`), read-only watchers, disposable copy-on-write image clones,
//! host VM capacity limits, and a bounded secret-free audit log.

pub mod audit;
pub mod backend;
pub mod engine;
mod error;
pub mod server;

pub use backend::{Backend, BackendMachine, HostBackend};
pub use engine::BrokerEngine;
pub use error::{Error, Result};
pub use server::ServerHandle;
