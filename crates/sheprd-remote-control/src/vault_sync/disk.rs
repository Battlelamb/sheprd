//! One recipient's mailbox on disk: `index.json` names every envelope it
//! keeps and what was acknowledged or lost; each envelope is its own
//! `SENDER-SEQ.json`. Directories are `0700` and files `0600`; the index
//! is replaced whole (temporary file, fsync, rename) after the envelopes
//! it names are written, so a crash leaves at worst an unnamed file,
//! which the next save removes.

use super::Error;
use crate::control::{fleet::MemberId, vault::sync::SyncEnvelope};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
};

const INDEX: &str = "index.json";
/// The largest index: every kept envelope's line, and the maps.
const MAX_INDEX: u64 = 4 * 1024 * 1024;

/// What a mailbox keeps of one envelope beside its file.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Item {
    pub(super) id: String,
    pub(super) sender: String,
    pub(super) seq: u64,
    /// When this daemon took it, Unix seconds: what its age counts from.
    pub(super) received_secs: u64,
    /// The decoded ciphertext size, which the cap counts.
    pub(super) bytes: usize,
}

/// One recipient's mailbox.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Mailbox {
    /// The highest sequence number acknowledged per sender.
    #[serde(default)]
    pub(super) acked: BTreeMap<String, u64>,
    /// The highest sequence number per sender that expired or was evicted
    /// before it was acknowledged.
    #[serde(default)]
    pub(super) lost: BTreeMap<String, u64>,
    /// Kept envelopes, ordered by sender then sequence.
    #[serde(default)]
    pub(super) items: Vec<Item>,
}

impl Mailbox {
    pub(super) fn bytes(&self) -> usize {
        self.items.iter().map(|item| item.bytes).sum()
    }
}

pub(super) fn recipient_dir(root: &Path, recipient: &MemberId) -> PathBuf {
    root.join(recipient.to_string())
}

/// The recipients with a mailbox, by their directory names.
pub(super) fn recipients(root: &Path) -> Result<Vec<MemberId>, Error> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => return Err(Error::io(root, source)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| Error::io(root, source))?;
        if let Some(id) = entry.file_name().to_str().and_then(MemberId::from_hex) {
            found.push(id);
        }
    }
    Ok(found)
}

pub(super) fn load(dir: &Path) -> Result<Mailbox, Error> {
    let path = dir.join(INDEX);
    let bytes = match read_bounded(&path, MAX_INDEX) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Mailbox::default());
        }
        Err(source) => return Err(Error::io(&path, source)),
    };
    serde_json::from_slice(&bytes).map_err(|source| Error::Format { path, source })
}

pub(super) fn read_envelope(dir: &Path, item: &Item) -> Result<SyncEnvelope, Error> {
    let path = dir.join(file_name(&item.sender, item.seq));
    let limit =
        u64::try_from(crate::control::vault::sync::MAX_ENVELOPE_BYTES * 2).unwrap_or(u64::MAX);
    let bytes = read_bounded(&path, limit).map_err(|source| Error::io(&path, source))?;
    serde_json::from_slice(&bytes).map_err(|source| Error::Format { path, source })
}

pub(super) fn write_envelope(dir: &Path, envelope: &SyncEnvelope) -> Result<(), Error> {
    private_dir(dir)?;
    let path = dir.join(file_name(&envelope.sender_member_id, envelope.seq));
    let bytes = serde_json::to_vec(envelope).map_err(|source| Error::Format {
        path: path.clone(),
        source,
    })?;
    replace(&path, &bytes)
}

/// Saves `mailbox` and removes every envelope file it no longer names; an
/// empty mailbox with nothing to remember goes entirely.
pub(super) fn save(dir: &Path, mailbox: &Mailbox) -> Result<(), Error> {
    if mailbox.items.is_empty() && mailbox.acked.is_empty() && mailbox.lost.is_empty() {
        return match std::fs::remove_dir_all(dir) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(Error::io(dir, error))
            }
            _ => Ok(()),
        };
    }
    private_dir(dir)?;
    let path = dir.join(INDEX);
    let bytes = serde_json::to_vec(mailbox).map_err(|source| Error::Format {
        path: path.clone(),
        source,
    })?;
    replace(&path, &bytes)?;
    let kept: std::collections::BTreeSet<String> = mailbox
        .items
        .iter()
        .map(|item| file_name(&item.sender, item.seq))
        .collect();
    let entries = std::fs::read_dir(dir).map_err(|source| Error::io(dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::io(dir, source))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name != INDEX && !kept.contains(name) {
            let path = entry.path();
            match std::fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::io(&path, error));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

pub(super) fn remove(dir: &Path) -> Result<(), Error> {
    match std::fs::remove_dir_all(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::io(dir, error)),
        _ => Ok(()),
    }
}

pub(super) fn private_dir(dir: &Path) -> Result<(), Error> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|source| Error::io(dir, source))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|source| Error::io(dir, source))?;
    }
    Ok(())
}

fn file_name(sender: &str, seq: u64) -> String {
    format!("{sender}-{seq:020}.json")
}

/// Writes `bytes` to a new `0600` file beside `path`, then renames it over.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let temporary = path.with_extension("tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options.open(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(source) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(Error::io(&temporary, source));
    }
    std::fs::rename(&temporary, path).map_err(|source| Error::io(path, source))
}

fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file over its bound",
        ));
    }
    Ok(bytes)
}
