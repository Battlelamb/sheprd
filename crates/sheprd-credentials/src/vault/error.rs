//! Why a vault call failed. The display text may reach a person or an
//! agent, so none of it carries a value or key material.

use std::{io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    // keep-sorted start
    #[error("device identity keys cannot be saved to the vault")]
    DeviceKeyNotAllowed,
    #[error("vault entry {name} already exists")]
    DuplicateName { name: String },
    #[error("vault data is not valid base64")]
    Encoding(#[source] base64::DecodeError),
    #[error("vault data is malformed")]
    Format(#[source] serde_json::Error),
    #[error(
        "this unlock method needs a hardware key with user presence; software-only keys are refused"
    )]
    HardwarePresenceRequired,
    #[error("vault credential metadata is missing or invalid")]
    InvalidCredentialMetadata,
    #[error("vault entry label is too long (max {limit} characters)")]
    InvalidLabel { limit: usize },
    #[error("vault entry name is invalid: must match [A-Za-z_][A-Za-z0-9_]* (1 to 128 bytes)")]
    InvalidName,
    #[error("vault entry note is too long (max {limit} bytes)")]
    InvalidNote { limit: usize },
    #[error("vault public key is invalid")]
    InvalidPublicKey,
    #[error("vault value must be non-blank text of at most {limit} bytes")]
    InvalidValue { limit: usize },
    #[error("vault file {path} could not be accessed")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("only broker metadata can be synced for a rotating credential")]
    LeaseValueNotAllowed,
    #[error("the local credential store could not be accessed")]
    LocalStore(#[from] crate::Error),
    #[error("vault is locked")]
    Locked,
    #[error("vault update is not addressed to this member")]
    NotRecipient,
    #[error("vault data could not be opened: wrong key, or tampered with")]
    Open,
    #[error("refusing vault file {path}: it must be an owner-only regular file, not a symlink")]
    Permissions { path: PathBuf },
    #[error("system random number generator failed")]
    Random(#[source] getrandom::Error),
    #[error("vault has no recipient key yet; unlock it once to create one")]
    RecipientMissing,
    #[error("vault data could not be sealed")]
    Seal,
    #[error("vault file {path} is too large")]
    TooLarge { path: PathBuf },
    #[error("vault holds too many entries (max {limit})")]
    TooManyEntries { limit: usize },
    #[error("no wrapped vault key for this unlock method")]
    UnknownUnlockMethod,
    #[error("unsupported vault format version {version}")]
    UnsupportedVersion { version: u32 },
    #[error(transparent)]
    Writer(#[from] crate::writer::Error),
    // keep-sorted end
}
