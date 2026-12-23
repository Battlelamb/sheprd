//! The virtual machines of a Mac, owned by a service of their own.
//!
//! Virtualization.framework runs a machine only as long as the process that
//! started it, so a machine started by the app ended, or had to be saved,
//! whenever the app quit, restarted, or updated. `sheprd-vm` is a per-user
//! launchd agent that starts them instead. The app is its client: it asks for
//! a machine, shows its screen, and hands it keys and clicks, and may come
//! and go while the machine runs.
//!
//! One XPC connection carries it all: requests and events as JSON
//! ([`protocol`]), a socket to the guest's agent as a file descriptor, and
//! each frame of a screen as the `IOSurface` the framework drew it into,
//! which is shared rather than copied.

#[cfg(target_os = "macos")]
pub mod client;
#[cfg(target_os = "macos")]
pub mod configuration;
#[cfg(target_os = "macos")]
pub mod daemon;
mod error;
#[cfg(target_os = "macos")]
pub mod install;
#[cfg(target_os = "macos")]
mod peer;
pub mod protocol;
#[cfg(target_os = "macos")]
pub mod service;
#[cfg(target_os = "macos")]
pub mod view;
#[cfg(target_os = "macos")]
pub mod xpc;

pub use error::{Error, Result};
