//! Mobile inbox edits are conditional on a live conversation and its revision.
//! The automation daemon releases a one-time ticket. Only its originating
//! session can consume it, and no prompt or endpoint is ever written to disk.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub const GRACE_MS: u64 = 15 * 60_000;
pub const MAX_DELAY_MS: u64 = 366 * 86_400_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub session: Uuid,
    pub revision: u64,
    /// Push alerts for this live chat on all paired devices. Older hosts omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_enabled: Option<bool>,
    pub settled: bool,
    pub until_ms: Option<u64>,
    pub limited: bool,
    pub reset_ms: Option<u64>,
    pub scheduled: bool,
    pub changed: bool,
    pub attempted: bool,
    pub expired: bool,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}
impl State {
    pub fn new() -> Self {
        Self::empty(Uuid::new_v4(), 0)
    }
    pub fn empty(session: Uuid, revision: u64) -> Self {
        Self {
            session,
            revision,
            push_enabled: Some(true),
            settled: false,
            until_ms: None,
            limited: false,
            reset_ms: None,
            scheduled: false,
            changed: false,
            attempted: false,
            expired: false,
        }
    }

    /// Reset transient inbox state without changing this chat's alert preference.
    pub fn reset(self, session: Uuid, revision: u64) -> Self {
        Self {
            push_enabled: self.push_enabled,
            ..Self::empty(session, revision)
        }
    }

    pub fn deferred(self) -> bool {
        self.settled || self.until_ms.is_some()
    }
    pub fn accepts(self, edit: Edit) -> bool {
        edit.session == self.session && edit.revision == self.revision
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    MutePush,
    UnmutePush,
    Snooze,
    Settle,
    Wake,
    Undo,
    Resume,
    Cancel,
    ResumeNow,
    UntilReset,
    /// Request a live confirmation. This edit alone never switches providers.
    RequestFailover(crate::Agent),
}

impl Action {
    /// A change to notification delivery needs explicit consent on the control socket.
    pub fn changes_push(self) -> bool {
        matches!(self, Self::MutePush | Self::UnmutePush)
    }

    pub fn push(enabled: bool) -> Self {
        if enabled {
            Self::UnmutePush
        } else {
            Self::MutePush
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub session: Uuid,
    pub revision: u64,
    pub action: Action,
    pub until_ms: Option<u64>,
}

pub fn directory() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("HERDR_AUTOMATE_HOME").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path).join("chat-recovery"));
    }
    Some(crate::worktree_rail::worktree_rail_dir()?.with_file_name("chat-recovery"))
}

/// A capability held only in the live session. A late or orphaned file
/// cannot cause a different chat (including a restored chat) to run.
#[derive(Debug)]
pub struct Ticket {
    path: PathBuf,
    // Held until cancellation or turn end. The OS also releases it on a crash.
    _owner: fs::File,
}
impl Ticket {
    pub fn arm(dir: &Path, now: u64, at: u64) -> io::Result<Self> {
        if at <= now || at - now > MAX_DELAY_MS || !active(dir, now) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "start or unpause Sheprd Automations first",
            ));
        }
        // Bound the scan and leave headroom for concurrent writers.
        if fs::read_dir(dir)?.take(512).count() >= 512 {
            return Err(io::Error::other("too many pending recoveries"));
        }
        let path = dir.join(format!("{at}-{}.waiting", Uuid::new_v4()));
        let temporary = path.with_extension("arming");
        crate::private::write(dir, &temporary, b"")?;
        let result = (|| {
            let owner = fs::OpenOptions::new().write(true).open(&temporary)?;
            owner.try_lock()?;
            fs::rename(&temporary, &path)?;
            Ok(Self {
                path,
                _owner: owner,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
    pub fn released(&self, now: u64) -> bool {
        self.path.with_extension("ready").is_file()
            && self.path.parent().is_some_and(|dir| active(dir, now))
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(self.path.with_extension("ready"));
    }
}

fn beat_age(dir: &Path, now: u64) -> Option<u64> {
    let bytes = crate::private::read_up_to(&dir.join("beat"), 8).ok()?;
    now.checked_sub(u64::from_le_bytes(bytes.try_into().ok()?))
}

fn active(dir: &Path, now: u64) -> bool {
    beat_age(dir, now).is_some_and(|age| age < 15_000)
}

/// A ready ticket reserves a slot from release through turn completion.
#[derive(Debug, Default)]
pub struct Releases {
    pub granted: usize,
    pub held: usize,
}

/// Distinguish a live session's file from one abandoned by a dead process.
fn owned(path: &Path) -> io::Result<bool> {
    let file = match fs::OpenOptions::new().write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Called under the daemon's agent reservation lock. The limit excludes
/// ordinary agents and starts, but includes any previous releases.
pub fn release(dir: &Path, now: u64, limit: usize) -> io::Result<Releases> {
    let beat = dir.join("beat");
    if limit == 0 {
        if let Err(e) = fs::remove_file(&beat)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
    } else if beat_age(dir, now).is_none_or(|age| age >= 6_000) {
        crate::private::write(dir, &beat, &now.to_le_bytes())?;
    }
    let mut releases = Releases::default();
    let mut waiting = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(releases),
        Err(e) => return Err(e),
    };
    // Count every reservation before granting any, independent of directory
    // order. A partial scan cannot safely admit new work.
    for (index, entry) in entries.enumerate() {
        if index >= 1024 {
            return Err(io::Error::other("too many recovery files"));
        }
        let entry = entry?;
        let path = entry.path();
        let Some(ext @ ("waiting" | "ready" | "arming")) =
            path.extension().and_then(|x| x.to_str())
        else {
            continue;
        };
        let Some((when, id)) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.split_once('-'))
        else {
            continue;
        };
        let Ok(when) = when.parse::<u64>() else {
            continue;
        };
        if Uuid::parse_str(id).is_err() || !entry.file_type()?.is_file() {
            continue;
        }
        if ext == "arming" && now.saturating_sub(when) <= GRACE_MS {
            continue;
        }
        if !owned(&path)? {
            let _ = fs::remove_file(path);
        } else if ext == "ready" {
            // Grace limits starting a turn, never how long it may run.
            releases.held += 1;
        } else if now.saturating_sub(when) > GRACE_MS {
            let _ = fs::remove_file(path);
        } else if when <= now {
            waiting.push((when, path));
        }
    }
    waiting.sort_unstable();
    for (_, path) in waiting {
        if releases.held >= limit {
            break;
        }
        match fs::rename(&path, path.with_extension("ready")) {
            Ok(()) => {
                releases.held += 1;
                releases.granted += 1;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(releases)
}

#[cfg(test)]
mod tests;
