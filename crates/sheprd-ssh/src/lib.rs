//! Native SSH2 client and remote Sheprd host installer shared by iOS and
//! Android through `sheprd-fleet-ffi`.
//!
//! Provides:
//! - Target validation (`user@host[:port]`, IPv6, `ssh://`)
//! - On-device Ed25519 SSH key generation & OpenSSH/PEM private key inspection
//! - Host-key TOFU probing & strict pinned SHA-256 verification
//! - Idempotent non-root Linux & macOS installation (`herdr-core`,
//!   `sheprd-remote-control`, `sheprd-acp`, optional coding agents)
//! - Two-phase zero-touch phone enrollment (`enroll` + phone-signed `relay-enroll`)

pub mod agents;
pub mod client;
pub mod error;
pub mod jobs;
pub mod keys;
pub mod manifest;
pub mod scripts;
pub mod target;

pub use client::AuthMethod;
pub use error::{Error, Result};
pub use jobs::{
    EnrolledHost, InstallPhase, InstallRequest, InstallSnapshot, InstallStep, PhoneEnrollment,
    RelayEnrollResult, StepState, cancel_install, poll_install, probe_host_key_blocking,
    start_install, submit_relay_enroll,
};
pub use keys::{
    GeneratedKeyPair, HostKeyInfo, InspectedKey, generate_ed25519, inspect_private_key,
};
pub use scripts::{CodingAgent, PreflightInfo, RelayConfigEntry, RemoteArch, RemoteOs};
pub use target::{DEFAULT_PORT, Target};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
