//! `STATE_DIR/vault/audit.jsonl`: which phone wrote or removed which key,
//! where, and how it ended. Never a value, nor a hash of one, which for a
//! short token would be a dictionary target.

use crate::control::vault::Target;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read as _, Write as _},
    path::Path,
};

/// The log is renamed to `audit.jsonl.1`, replacing the last, past this.
const MAX_LOG: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(super) struct Event<S = String, Place = Target, Outcome = String> {
    /// Unix seconds.
    pub(super) time: u64,
    pub(super) action: S,
    pub(super) name: S,
    pub(super) device: S,
    pub(super) target: Place,
    pub(super) dest: S,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) request: Option<S>,
    pub(super) result: Outcome,
}

/// Appends `event` in `dir`. A log that cannot be written stops nothing,
/// as the write it tells of already happened.
pub(super) fn append<T: Serialize>(dir: &Path, event: &Event<&str, &Target, T>) {
    if let Err(error) = try_append(dir, event) {
        tracing::warn!(%error, "could not write the vault's audit log");
    }
}

fn try_append<T: Serialize>(dir: &Path, event: &Event<&str, &Target, T>) -> io::Result<()> {
    let path = dir.join("audit.jsonl");
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    if fs::metadata(&path).is_ok_and(|meta| meta.len() + line.len() as u64 > MAX_LOG) {
        fs::rename(&path, dir.join("audit.jsonl.1"))?;
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(&path)?.write_all(&line)
}

/// Decode only the metadata fields we write, even if a newer daemon adds
/// fields. A missing log is normal before the first delivery.
pub(super) fn read(
    dir: &Path,
    from: Option<&str>,
    since: Option<u64>,
) -> Result<Vec<Event>, super::Error> {
    let file = match fs::File::open(dir.join("audit.jsonl")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(super::Error::Read(error)),
    };
    let mut log = String::new();
    file.take(MAX_LOG + 1)
        .read_to_string(&mut log)
        .map_err(super::Error::Read)?;
    if log.len() as u64 > MAX_LOG {
        return Err(super::Error::Read(io::ErrorKind::InvalidData.into()));
    }
    let mut events = Vec::new();
    for line in log.lines() {
        let event: Event = serde_json::from_str(line).map_err(super::Error::Unreadable)?;
        if from.is_none_or(|id| event.device == id) && since.is_none_or(|time| event.time >= time) {
            events.push(event);
        }
    }
    Ok(events)
}
