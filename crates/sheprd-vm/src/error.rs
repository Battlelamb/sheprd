use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{command} failed: {stderr}")]
    Command { command: String, stderr: String },
    /// What Virtualization said, as its message: an `NSError` cannot leave
    /// the main thread.
    #[error("{0}")]
    Framework(String),
    #[error("This machine was made for hardware this Mac does not have")]
    Hardware,
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The service exited, or never started, with the request unanswered.
    #[error("The virtual machine service stopped")]
    Lost,
    #[error("No home directory to keep the service in")]
    NoHome,
    #[error("Sheprd's virtual machine service is missing from this build")]
    NotBundled,
    #[error("The virtual machine service sent a message this version cannot read")]
    Protocol(#[from] serde_json::Error),
    /// The service's answer to a request it did not carry out.
    #[error("{0}")]
    Refused(String),
    #[error("The virtual machine service did not answer")]
    TimedOut,
    #[error("This Mac cannot run virtual Macs")]
    Unsupported,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
