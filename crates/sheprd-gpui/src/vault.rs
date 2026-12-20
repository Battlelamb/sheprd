//! The desktop vault (`docs/mobile-secret-vault-plan.md`, Desktop vault):
//! `sheprd_credentials::vault` kept in Sheprd's own config directory, its
//! metadata key and wrapped vault key in the build's credential store.
//! Settings > Vault manages it and the `:::secret` card fills from it.
//! Listing and matching entries needs no unlock; reading a value needs the
//! vault key, held for one action or a ten minute window. Disk, keyring,
//! and crypto work always runs on a background worker.

mod backend;
mod clipboard;
mod error;
mod keys;
mod matching;
mod os_lock;
mod service;
mod session;
mod sync_client;
mod sync_service;
mod unlockers;

pub(crate) use clipboard::paste_once;
#[allow(unused_imports)]
pub(crate) use error::Error as VaultError;
pub(crate) use matching::{ScopeChoice, ScopeSummary, SyncBadge};
pub(crate) use service::DesktopVault;
#[allow(unused_imports)]
pub(crate) use sync_client::{Peer, SyncStatus, SyncTransport};
#[allow(unused_imports)]
pub(crate) use sync_service::{SyncContext, SyncSource, SyncUi};

#[cfg(test)]
pub(crate) use unlockers::TestPresence;

/// A vault in `dir` whose keys live in memory, behind `presence`.
#[cfg(test)]
pub(crate) fn backend_for_tests(
    dir: std::path::PathBuf,
    presence: std::sync::Arc<dyn unlockers::PresenceAuthenticator>,
) -> backend::Backend {
    backend::Backend::new(dir, Box::new(keys::MemorySource::default()), presence)
}

/// The action running, so its button shows progress at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Busy {
    Unlocking,
    Absorbing,
    Saving,
    Deleting,
    Revealing,
    Syncing,
    Enrolling,
    Removing,
    CheckingCard,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
