//! Typed errors for host-side ACP agent installation and authentication.

use std::io;

use thiserror::Error;

/// Failures when installing or authenticating an ACP coding agent on a host.
#[derive(Debug, Error)]
pub enum Error {
    // keep-sorted start
    #[error("agent `{0}` cannot be installed automatically on this host")]
    CannotInstall(&'static str),
    #[error("could not locate agent credentials directory: {0}")]
    ConfigDir(#[from] crate::local_path::PathError),
    #[error("could not create agent credentials directory: {0}")]
    CreateEnvDir(#[source] io::Error),
    #[error("installation failed: {0}")]
    InstallFailed(String),
    #[error("installation timed out after {0} seconds")]
    InstallTimedOut(u64),
    #[error("invalid API key format")]
    InvalidApiKey,
    #[error("no headless sign-in command available for {0}")]
    NoLoginCommand(&'static str),
    #[error("sign-in process does not accept text input")]
    NoStdin,
    #[error("could not send code to sign-in process: {0}")]
    SendInput(#[source] io::Error),
    #[error("could not start `{program}`: {source}")]
    Spawn {
        program: String,
        #[source]
        source: io::Error,
    },
    #[error("update failed: {0}")]
    UpdateFailed(String),
    #[error("update timed out after {0} seconds")]
    UpdateTimedOut(u64),
    #[error("could not write agent credential file: {0}")]
    WriteEnvFile(#[source] io::Error),
    // keep-sorted end
}

pub type Result<T> = std::result::Result<T, Error>;
