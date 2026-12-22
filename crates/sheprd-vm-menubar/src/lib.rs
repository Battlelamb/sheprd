//! Native macOS menu bar application for managing local virtual machines and
//! authenticated MCP access through `sheprd-machine-broker`.
//!
//! Host desktop control is impossible by construction: neither this app nor
//! `sheprd-machine-broker` requests Accessibility or Screen Recording
//! permissions on the host Mac.

pub mod activity;
pub mod agents;
pub mod clock;
pub mod controller;
#[cfg(target_os = "macos")]
pub mod guest_view;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod model;
pub mod names;
pub mod overview;
pub mod prefs;
pub mod viewer;
