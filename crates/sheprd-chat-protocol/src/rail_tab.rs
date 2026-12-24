//! Tabs an agent opens in the chat right sidebar (revision 19).
//!
//! A tab shows one Luau component, the same `sheprd.mod { init, update, view }`
//! the `show` tool puts in a message. Its source is a file the agent writes
//! in the chat's own folder ([`dir`], [`file`]), never part of the
//! conversation: the transcript names each tab's version and the hash of its
//! source, and a client loads the source when it shows the tab
//! (`Command::LoadRailTab`). The chat program keeps each version as a file of
//! its own ([`version_file`]). The person closes tabs; a closed tab is kept
//! so it can be reopened, and the agent is told not to open it again unless
//! asked. The person turns the tabs on for a chat with the rail's **+**
//! button: while on, the agent is told to show what they ask for in tabs.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::EndpointId;

/// The most tabs open at once.
pub const MAX_OPEN: usize = 8;
/// The most closed tabs kept for reopening; the oldest goes first.
pub const MAX_CLOSED: usize = 4;
/// The longest tab title, in bytes.
pub const MAX_TITLE: usize = 48;
/// Versions kept of each tab; an older one's file is removed.
pub const MAX_VERSIONS: u32 = 4;
/// The longest source, in bytes, as for a component in a message.
pub const MAX_SOURCE: usize = crate::component::MAX_SOURCE;

/// The folder holding chat `chat`'s tab files: private to the person, on the
/// machine that runs the chat.
pub fn dir(chat: &EndpointId) -> Option<PathBuf> {
    crate::endpoint_dir().map(|dir| dir.join(format!("{chat}.tabs")))
}

/// The file the agent writes tab `id`'s source to.
pub fn file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.luau"))
}

/// The chat program's copy of tab `id` at `version`.
pub fn version_file(dir: &Path, id: &str, version: u32) -> PathBuf {
    dir.join(".versions").join(format!("{id}.{version}.luau"))
}

/// One tab: a Luau component under a title, named by its source's hash.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailTab {
    /// A stable name of letters, digits, `-`, or `_`; writing it again adds
    /// a version.
    pub id: String,
    pub title: String,
    /// 1 for the first write, one more for each later one.
    pub version: u32,
    /// The SHA-256 of this version's source, in lowercase hex.
    pub hash: String,
}

impl RailTab {
    /// Whether the id, title, version, and hash fit.
    pub fn fits(&self) -> bool {
        valid_title(&self.title)
            && crate::rail::valid_id(&self.id)
            && self.version > 0
            && crate::valid_media_id(&self.hash)
    }
}

/// Whether `title` is a short single line.
pub fn valid_title(title: &str) -> bool {
    !title.trim().is_empty() && title.len() <= MAX_TITLE && !title.chars().any(char::is_control)
}

/// A chat's tabs, open and closed, and whether the person asked for them.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RailTabs {
    /// The person pressed **+**: the agent shows what they ask for in tabs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    /// Open tabs, in the order they opened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<RailTab>,
    /// Tabs the person closed, the most recent first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<RailTab>,
}

impl RailTabs {
    /// Whether there is nothing to show or tell.
    pub fn is_empty(&self) -> bool {
        !self.on && self.open.is_empty() && self.closed.is_empty()
    }

    /// The tab `id`, open or closed.
    pub fn get(&self, id: &str) -> Option<&RailTab> {
        self.open
            .iter()
            .chain(&self.closed)
            .find(|tab| tab.id == id)
    }

    /// Whether every tab fits and the lists keep their bounds.
    pub fn fits(&self) -> bool {
        self.open.len() <= MAX_OPEN
            && self.closed.len() <= MAX_CLOSED
            && self.open.iter().chain(&self.closed).all(RailTab::fits)
    }

    /// Writes `tab` where it is: in place when open, or still closed when the
    /// person closed it, so a write never reopens a tab behind their back.
    /// A new tab opens last.
    pub(crate) fn write(&mut self, tab: &RailTab) -> crate::Result<()> {
        if !tab.fits() {
            return Err(crate::Error::RailTab);
        }
        let known = self
            .open
            .iter_mut()
            .chain(&mut self.closed)
            .find(|known| known.id == tab.id);
        if let Some(known) = known {
            known.clone_from(tab);
            return Ok(());
        }
        if self.open.len() >= MAX_OPEN {
            return Err(crate::Error::RailTab);
        }
        self.open.push(tab.clone());
        Ok(())
    }

    /// Closes the open tab `id`; closing the last one turns the tabs off.
    pub(crate) fn close(&mut self, id: &str) {
        let Some(index) = self.open.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = self.open.remove(index);
        self.closed.retain(|known| known.id != id);
        self.closed.insert(0, tab);
        self.closed.truncate(MAX_CLOSED);
        if self.open.is_empty() {
            self.on = false;
        }
    }

    /// Opens the closed tab `id` again, last, and turns the tabs on.
    pub(crate) fn reopen(&mut self, id: &str) -> crate::Result<()> {
        let Some(index) = self.closed.iter().position(|tab| tab.id == id) else {
            return Ok(());
        };
        if self.open.len() >= MAX_OPEN {
            return Err(crate::Error::RailTab);
        }
        let tab = self.closed.remove(index);
        self.open.push(tab);
        self.on = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
