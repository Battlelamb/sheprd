//! The vault (`docs/mobile-secret-vault-plan.md`): sealed records in the
//! format every platform shares, the encrypted on-disk store, X-Wing sealed
//! sync updates and their per-entry version tree, desktop unlock windows,
//! and the computer-scope `env` file. Every call that touches disk blocks,
//! so callers run it on a background worker, never on the UI thread. No
//! value ever reaches a log, a `Debug` string, or an error message.

pub mod auto_capture;
pub mod env_store;
mod error;
mod fsio;
mod merge;
mod model;
mod seal;
mod store;
mod sync;
mod unlock;
mod xwing;

pub use error::{Error, Result};
pub use merge::{
    Applied, DeliverySet, Member, PendingProposal, ProposalReason, ReceiptVerifier, Rejection,
    Replica, Resync, Role, Route, SeqOutcome, SequenceTracker, VersionTree, resync_needed,
    route_update,
};
pub use model::{
    CredentialOrigin, DeliveryRecord, DeliveryState, DeliveryTarget, Entry, MAX_ENTRIES, MAX_LABEL,
    MAX_NOTE, Records, Scope, SyncMode, validate_label, validate_name, validate_note,
    validate_value,
};
pub use seal::{NONCE_LEN, TAG_LEN, VaultKey, open_value, seal_value, seal_value_with_nonce};
pub use store::{Absorbed, MetadataKey, NewEntry, PendingSeal, VaultStore};
pub use sync::{
    EntryUpdate, Envelope, OUTBOX_TTL_SECS, Recipient, Revocation, SEGMENT_LEN, SYNC_INFO, Sender,
    SyncPayload, SyncValue, TOMBSTONE_TTL_SECS, UpdateBody, Version, WrappedRecipient, open_update,
    seal_update,
};
pub use unlock::{
    KeyWrappers, LockEvent, Presence, UNLOCK_WINDOW, UnlockDuration, UnlockMethod, UnlockSession,
    WrappedKey,
};
pub use xwing::{
    CIPHERTEXT_LEN as XWING_CIPHERTEXT_LEN, PUBLIC_LEN as XWING_PUBLIC_LEN,
    SECRET_LEN as XWING_SECRET_LEN, XWingPublicKey, XWingSecretKey,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
