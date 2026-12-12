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
    Snooze,
    Settle,
    Wake,
    Undo,
    Resume,
    Cancel,
    ResumeNow,
    UntilReset,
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
        crate::private::write(dir, &path, b"")?;
        Ok(Self { path })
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

/// Called only by the existing automation daemon, on its normal beat.
pub fn release(dir: &Path, now: u64, room: usize) -> io::Result<usize> {
    let beat = dir.join("beat");
    if room == 0 {
        let _ = fs::remove_file(beat);
    } else if beat_age(dir, now).is_none_or(|age| age >= 6_000) {
        crate::private::write(dir, &beat, &now.to_le_bytes())?;
    }
    if !dir.is_dir() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(dir)?.take(1024).flatten() {
        let path = entry.path();
        let Some(ext @ ("waiting" | "ready")) = path.extension().and_then(|x| x.to_str()) else {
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
        if Uuid::parse_str(id).is_err() || !entry.file_type().is_ok_and(|ty| ty.is_file()) {
            continue;
        }
        if now.saturating_sub(when) > GRACE_MS {
            let _ = fs::remove_file(path);
        } else if when <= now
            && ext == "waiting"
            && count < room
            && fs::rename(&path, path.with_extension("ready")).is_ok()
        {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paused_cancelled_and_expired_tickets_cannot_fire() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        release(&dir, 100, 1)?;
        let a = Ticket::arm(&dir, 101, 110)?;
        drop(Ticket::arm(&dir, 101, 110)?);
        assert_eq!(release(&dir, 109, 1)?, 0);
        assert_eq!(release(&dir, 110, 0)?, 0);
        assert!(Ticket::arm(&dir, 110, 120).is_err());
        assert!(!a.released(110));
        assert_eq!(release(&dir, 111, 1)?, 1);
        assert!(a.released(111));
        assert_eq!(release(&dir, 111, 0)?, 0);
        assert!(!a.released(111));
        assert_eq!(release(&dir, 112, 1)?, 0);
        let b = Ticket::arm(&dir, 113, 120)?;
        assert_eq!(release(&dir, 121 + GRACE_MS, 1)?, 0);
        assert!(!b.released(121 + GRACE_MS));
        fs::remove_dir_all(dir)
    }
}
