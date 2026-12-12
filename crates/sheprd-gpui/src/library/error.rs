//! Failures of the Library section and its host jobs.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("the picture was no longer wanted")]
    Cancelled,
    #[error(transparent)]
    Card(#[from] super::card::Error),
    #[error("the host command failed: {0}")]
    Host(#[from] sheprd_client::Error),
    #[error(transparent)]
    Library(#[from] sheprd_library::Error),
    #[error("the host's answer could not be read: {0}")]
    Malformed(#[from] serde_json::Error),
    #[error("{host} is not connected")]
    NotConnected { host: String },
    #[error(transparent)]
    Picture(#[from] crate::chat::visual::Error),
    #[error("the picture could not be read: {0}")]
    Read(#[source] std::io::Error),
    #[error("this file is too large to copy here; it is on {host} at {path}")]
    TooLarge { host: String, path: String },
    #[error("the library worker stopped")]
    WorkerStopped,
}
