//! What the last workspace a phone made on this computer was made with, so
//! the New Workspace form of every phone paired with it opens the same way.
//! Each computer keeps its own (`edited`); a phone takes the latest among
//! those it is paired with.

use super::edited::Edited;
use serde::{Deserialize, Serialize};

/// The longest folder, in characters.
const MAX_FOLDER_CHARS: usize = 4_096;
/// The longest of the other values, in characters.
const MAX_VALUE_CHARS: usize = 200;

/// The choices worth making again. The branch, title, and prompt were that
/// workspace's own and are not kept.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecentWorkspace {
    pub folder: String,
    /// The repository of `folder`, by the name every computer knows it by.
    #[serde(default)]
    pub project: String,
    /// What it started from, as the phones name it: `folder`, `new_branch`,
    /// `branch`, `pull`, `issue`, or `checkout`. Only phones read it, so a
    /// name this daemon does not know is kept.
    #[serde(default)]
    pub start: String,
    /// What its first pane ran: `chat` or `shell`.
    #[serde(default)]
    pub opens: String,
    #[serde(default)]
    pub agent: String,
    /// WorktreeBackend wire name, kept opaque for newer phones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// The phone chose this computer for its room, not by name.
    #[serde(default)]
    pub least_busy: bool,
    /// Milliseconds since the Unix epoch, by this computer's clock.
    #[serde(default)]
    pub updated_ms: u64,
}

impl RecentWorkspace {
    /// Whether it says where a workspace was made, in values a form can show.
    pub fn is_usable(&self) -> bool {
        let plain = |value: &str, max: usize| {
            value.chars().count() <= max && !value.chars().any(char::is_control)
        };
        !self.folder.trim().is_empty()
            && plain(&self.folder, MAX_FOLDER_CHARS)
            && self
                .terminal
                .as_deref()
                .is_none_or(|name| plain(name, MAX_VALUE_CHARS))
            && self
                .backend
                .as_deref()
                .is_none_or(|name| plain(name, MAX_VALUE_CHARS))
            && [&self.project, &self.start, &self.opens, &self.agent]
                .into_iter()
                .all(|value| plain(value, MAX_VALUE_CHARS))
    }
}

impl Edited for RecentWorkspace {
    fn updated_ms(&self) -> u64 {
        self.updated_ms
    }

    fn bounded(self, updated_ms: u64) -> Self {
        if self.is_usable() {
            Self { updated_ms, ..self }
        } else {
            Self::default()
        }
    }
}
