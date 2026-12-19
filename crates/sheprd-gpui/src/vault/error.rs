//! Why a desktop vault action failed. The text may reach a person in
//! Settings or on a secret card, so none of it carries a value or key.

use std::io;

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    // keep-sorted start
    #[error("the vault's unlock data is damaged")]
    CorruptKey,
    #[error(transparent)]
    Credentials(#[from] sheprd_credentials::Error),
    #[error("that GPG key is not on a smartcard or security key")]
    GpgNotOnCard,
    #[error("no GPG secret key {fingerprint} with an encryption subkey")]
    GpgNoKey { fingerprint: String },
    #[error("GPG could not list secret keys")]
    GpgUnavailable(#[source] io::Error),
    #[error("vault file could not be written")]
    Io(#[source] io::Error),
    #[error("the vault holds entries but no unlock method on this computer opens them")]
    KeyLost,
    #[error("keep at least one unlock method, or nothing opens the vault")]
    LastMethod,
    #[error("no vault entry {name}")]
    Missing { name: String },
    #[error("{device_id} is not enrolled to unlock this vault")]
    NotEnrolled { device_id: String },
    #[cfg_attr(test, allow(dead_code))]
    #[error("Sheprd's configuration directory is unavailable")]
    NoDirectory,
    #[error("sync needs this computer in a fleet with Receive the vault turned on")]
    SyncUnavailable,
    #[error("the vault sync state is damaged")]
    SyncState,
    /// A [`super::SyncTransport`] could not reach its daemon.
    #[cfg_attr(not(test), allow(dead_code))]
    #[error("the vault sync service could not be reached")]
    SyncTransport(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[error("vault unlock data is malformed")]
    Wrappers(#[source] serde_json::Error),
    #[error(transparent)]
    Vault(#[from] sheprd_credentials::vault::Error),
    // keep-sorted end
}

pub(crate) type Result<T, E = Error> = std::result::Result<T, E>;
