//! Notes the user keeps on checkouts, to remember what each of many worktrees
//! is for or waiting on. They belong to this client alone: never sent to the
//! daemon nor written into the repository. Like teleport marks they are keyed
//! by endpoint, repository, and branch, because workspace IDs do not survive
//! a daemon restart. Every window shows the same notes.
//!
//! The same file keeps the checkouts the user or an agent protected from
//! cleanup: merged-worktree removal and its suggestions skip them, even once
//! their pull request is merged.
use crate::state_file;
use gpui::{App, Global};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Notes kept; the least recently edited go first beyond this.
const MAX_NOTES: usize = 512;
/// Protected checkouts kept; beyond this a new protection is refused.
const MAX_PROTECTED: usize = 512;
/// Characters in one note. A note is a reminder, not a document.
pub(crate) const MAX_CHARS: usize = 500;
/// Bytes in each part of a checkout's key. A longer key gets no note, so
/// every note the store accepts fits in the file it reads back.
const MAX_FIELD_BYTES: usize = 1024;
/// Room for the most notes the store keeps, each as large as it accepts:
/// JSON escapes at most double a string's bytes (quotes and backslashes are
/// one byte each), plus the field names and punctuation.
const MAX_FILE_BYTES: u64 = (MAX_NOTES * (2 * (MAX_CHARS * 4 + 3 * MAX_FIELD_BYTES) + 128)
    + MAX_PROTECTED * (2 * 3 * MAX_FIELD_BYTES + 96)
    + 96) as u64;
const FILE: &str = "worktree-notes.json";

/// The checkout a note is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Checkout {
    pub(crate) endpoint: String,
    pub(crate) repo_key: String,
    pub(crate) branch: String,
}

impl Checkout {
    fn valid(&self) -> bool {
        [&self.endpoint, &self.repo_key, &self.branch]
            .iter()
            .all(|field| !field.is_empty() && field.len() <= MAX_FIELD_BYTES)
    }

    fn is(&self, endpoint: &str, repo_key: &str, branch: &str) -> bool {
        self.endpoint == endpoint && self.repo_key == repo_key && self.branch == branch
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Note {
    #[serde(flatten)]
    pub(crate) checkout: Checkout,
    pub(crate) text: String,
}

impl Note {
    fn valid(&self) -> bool {
        self.checkout.valid() && clean(&self.text) == self.text && !self.text.is_empty()
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    notes: Vec<Note>,
    /// Absent from files written before protection existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    protected: Vec<Checkout>,
}

/// One line of bounded text, free of control and bidirectional formatting
/// characters, with its runs of whitespace collapsed.
pub(crate) fn clean(text: &str) -> String {
    let spaced: String = text
        .chars()
        .take(MAX_CHARS * 4)
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect();
    crate::notifications::safe_text(&spaced, MAX_CHARS * 4)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Reads the saved file. Notes and protections are checked apart: a damaged
/// note costs the notes, never the protections, and a damaged protection
/// costs only itself, so cleanup keeps leaving every readable one alone.
fn parse(bytes: &[u8]) -> crate::Result<Saved> {
    let Saved { notes, protected } = serde_json::from_slice(bytes)?;
    let notes = if notes.len() > MAX_NOTES || !notes.iter().all(Note::valid) {
        tracing::warn!(error = %crate::Error::InvalidWorktreeNotes, "Dropping damaged worktree notes");
        Vec::new()
    } else {
        notes
    };
    let protected = protected
        .into_iter()
        .filter(Checkout::valid)
        .take(MAX_PROTECTED)
        .collect();
    Ok(Saved { notes, protected })
}

/// The app's notes, oldest edit first.
#[derive(Default)]
pub(crate) struct Notes {
    notes: Vec<Note>,
    /// Checkouts cleanup leaves alone, oldest protection first.
    protected: Vec<Checkout>,
    writer: Option<state_file::Writer<Saved>>,
    quitting: bool,
    /// Counts changes, so a prepared list can tell it is out of date.
    revision: u64,
}

impl Global for Notes {}

impl Notes {
    fn path() -> Option<PathBuf> {
        crate::preferences::state_dir().map(|dir| dir.join(FILE))
    }

    /// Called before starting GPUI, like the browser tabs. A missing or
    /// damaged file starts with no notes.
    pub(crate) fn load() -> Self {
        Self::at(Self::path())
    }

    fn at(path: Option<PathBuf>) -> Self {
        let Saved { notes, protected } = path
            .as_deref()
            .map(|path| {
                state_file::read(path, MAX_FILE_BYTES)
                    .and_then(|bytes| bytes.as_deref().map_or_else(|| Ok(Saved::default()), parse))
            })
            .transpose()
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "Cannot restore worktree notes");
                None
            })
            .unwrap_or_default();
        let writer =
            path.and_then(
                |path| match state_file::Writer::start("worktree-notes", path) {
                    Ok(writer) => Some(writer),
                    Err(error) => {
                        tracing::warn!(%error, "Cannot start the worktree notes worker");
                        None
                    }
                },
            );
        Self {
            notes,
            protected,
            writer,
            quitting: false,
            revision: 0,
        }
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(self);
        cx.on_app_quit(|cx| {
            let notes = cx.global_mut::<Self>();
            notes.quitting = true;
            let writer = notes.writer.take();
            cx.background_executor().spawn(async move {
                if let Some(writer) = writer {
                    writer.finish();
                }
            })
        })
        .detach();
    }

    /// Runs `f` against the app's notes, creating an unsaved set for
    /// fixtures that never installed them.
    pub(crate) fn update<R>(cx: &mut App, f: impl FnOnce(&mut Self) -> R) -> R {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        f(cx.global_mut::<Self>())
    }

    /// The app's notes, or none for fixtures that never installed them.
    pub(crate) fn of(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    pub(crate) fn get(&self, endpoint: &str, repo_key: &str, branch: &str) -> Option<&str> {
        self.notes
            .iter()
            .find(|note| note.checkout.is(endpoint, repo_key, branch))
            .map(|note| note.text.as_str())
    }

    /// Whether cleanup must leave the checkout alone.
    pub(crate) fn is_protected(&self, endpoint: &str, repo_key: &str, branch: &str) -> bool {
        self.protected
            .iter()
            .any(|checkout| checkout.is(endpoint, repo_key, branch))
    }

    /// Protects the checkout from cleanup, or lifts its protection.
    /// Returns whether anything changed. An invalid key is never protected,
    /// and once the store is full a new protection is refused rather than
    /// dropping an older one, which cleanup would then remove.
    pub(crate) fn set_protected(&mut self, checkout: Checkout, protected: bool) -> bool {
        if !checkout.valid() {
            return false;
        }
        let position = self.protected.iter().position(|old| *old == checkout);
        match (position, protected) {
            (Some(_), true) | (None, false) => return false,
            (Some(index), false) => {
                self.protected.remove(index);
            }
            (None, true) if self.protected.len() >= MAX_PROTECTED => return false,
            (None, true) => self.protected.push(checkout),
        }
        self.revision += 1;
        self.save();
        true
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// Every note, most recently edited first.
    pub(crate) fn recent(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter().rev()
    }

    /// Writes `text` as the checkout's note, or removes the note when the
    /// cleaned text is empty. Returns whether anything changed.
    pub(crate) fn set(&mut self, checkout: Checkout, text: &str) -> bool {
        if !checkout.valid() {
            return false;
        }
        let text = clean(text);
        let position = self.notes.iter().position(|note| note.checkout == checkout);
        if position.is_some_and(|index| self.notes[index].text == text) {
            return false;
        }
        if let Some(index) = position {
            self.notes.remove(index);
        } else if text.is_empty() {
            return false;
        }
        if !text.is_empty() {
            self.notes.push(Note { checkout, text });
            if self.notes.len() > MAX_NOTES {
                let excess = self.notes.len() - MAX_NOTES;
                self.notes.drain(..excess);
            }
        }
        self.revision += 1;
        self.save();
        true
    }

    fn save(&self) {
        if self.quitting {
            return;
        }
        if let Some(writer) = &self.writer {
            writer.save(Saved {
                notes: self.notes.clone(),
                protected: self.protected.clone(),
            });
        }
    }
}

#[cfg(test)]
mod tests;
