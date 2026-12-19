//! What phones' deliveries left on this computer, in
//! `STATE_DIR/vault/held.json`: names, places, and which phone, never a
//! value. Each write has a generation that only grows, so a removal that
//! arrives late never takes a newer value away.

use super::Error;
use crate::control::DeviceId;
use serde::{Deserialize, Serialize};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// The most places remembered; past it, the oldest writes are forgotten,
/// though what they wrote stays.
const MAX_HELD: usize = 2048;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The last generation given out.
    generation: u64,
    held: Vec<Entry>,
}

/// The latest write to one place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) device: DeviceId,
    pub(super) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) workspace: Option<String>,
    /// The worktree written into: workspace ids can be given out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree: Option<String>,
    pub(super) dest: String,
    pub(super) generation: u64,
    pub(super) written: u64,
}

impl Entry {
    /// The place on the wire, independent of which phone wrote it.
    pub(super) fn at(&self, name: &str, workspace: Option<&str>, dest: &str) -> bool {
        self.name == name && self.workspace.as_deref() == workspace && self.dest == dest
    }

    /// Whether a write to one place changed the other's: the same key at
    /// the same destination, or the same file when either write was the
    /// whole of it, whatever the keys.
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        if self.worktree != other.worktree {
            return false;
        }
        let whole = |entry: &Self| entry.dest.starts_with("file:");
        if whole(self) || whole(other) {
            let path = self.path();
            return path.is_some() && path == other.path();
        }
        self.name == other.name && self.dest == other.dest
    }

    /// The path under the worktree, for the destinations that have one.
    fn path(&self) -> Option<&str> {
        ["env-file:", "file:"]
            .iter()
            .find_map(|prefix| self.dest.strip_prefix(prefix))
    }
}

pub(super) struct Ledger {
    file: PathBuf,
    saved: Saved,
}

impl Ledger {
    /// The record in `dir`, empty before the first write. One that does not
    /// read is an error: starting over would give generations out again.
    pub(super) fn load(dir: &Path) -> Result<Self, Error> {
        let file = dir.join("held.json");
        let saved = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(Error::Unreadable)?,
            Err(error) if error.kind() == ErrorKind::NotFound => Saved::default(),
            Err(error) => return Err(Error::Read(error)),
        };
        Ok(Self { file, saved })
    }

    /// The next generation, saved before anything is written under it.
    pub(super) fn reserve(&mut self) -> Result<u64, Error> {
        self.saved.generation += 1;
        self.save()?;
        Ok(self.saved.generation)
    }

    /// Records `entry` as the latest write to its place.
    pub(super) fn record(&mut self, entry: Entry) -> Result<(), Error> {
        self.saved.held.retain(|held| !held.overlaps(&entry));
        self.saved.held.push(entry);
        let extra = self.saved.held.len().saturating_sub(MAX_HELD);
        self.saved.held.drain(..extra);
        self.save()
    }

    pub(super) fn forget(&mut self, generation: u64) -> Result<(), Error> {
        self.saved.held.retain(|held| held.generation != generation);
        self.save()
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.saved.held
    }

    /// Whether a write after `generation` took the place of what `name`
    /// wrote to `dest` for `workspace`.
    pub(super) fn superseded(
        &self,
        name: &str,
        workspace: Option<&str>,
        dest: &str,
        generation: u64,
    ) -> bool {
        self.saved.held.iter().any(|held| {
            held.generation > generation
                && held.workspace.as_deref() == workspace
                && held.overlaps(&Entry {
                    name: name.to_owned(),
                    dest: dest.to_owned(),
                    ..held.clone()
                })
        })
    }

    fn save(&self) -> Result<(), Error> {
        Ok(crate::app::edited::save(&self.file, &self.saved)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
