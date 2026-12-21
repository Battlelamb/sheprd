//! What one chat's rail shows of the agent's tabs: which tab is in front,
//! the tab **+** asked for until the agent writes one, which versions the
//! person has seen, and the last close they may undo. The tabs themselves
//! are in the transcript ([`RailTabs`]).

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

use sheprd_chat_protocol::{EntryId, RailTab, RailTabs};

use super::widgets::luau::Key;

/// How long the rail offers to undo a close.
pub(crate) const UNDO: Duration = Duration::from_secs(4);

/// The message number no entry has: components under it are rail tabs.
const RAIL_ENTRY: EntryId = EntryId(u64::MAX);

/// Where a tab's component runs among the chat's components.
pub(crate) fn key(id: &str) -> Key {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    // Truncating the hash only narrows it; ids stay apart in practice and
    // a clash merely restarts the other tab's component.
    (RAIL_ENTRY, hasher.finish() as usize)
}

/// Whether `key` is a rail tab's rather than a message's.
pub(crate) fn is_tab(key: Key) -> bool {
    key.0 == RAIL_ENTRY
}

/// What the rail shows below its tabs.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum Front {
    /// The chat's own sections: pull requests, shells, changed files.
    #[default]
    Context,
    /// The agent's tab of this id.
    Tab(String),
    /// The tab **+** asked for, until the agent writes one.
    Asked,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TabsUi {
    pub(crate) front: Front,
    /// Whether the list of closed tabs is open.
    pub(crate) closed_open: bool,
    /// The tab just closed and when, while it may be undone.
    undo: Option<(String, Instant)>,
    /// The version of each tab the person last had in front.
    seen: HashMap<String, u32>,
    /// Each open tab's version at the last sync, to tell what the agent wrote.
    known: HashMap<String, u32>,
}

impl TabsUi {
    /// Follows the transcript's tabs: a tab the agent writes while **+**
    /// waits comes to the front, a tab in front that closed gives way to
    /// the Context, and what the person had in front counts as seen.
    pub(crate) fn sync(&mut self, tabs: &RailTabs) {
        let written = tabs
            .open
            .iter()
            .find(|tab| self.known.get(&tab.id) != Some(&tab.version));
        if self.front == Front::Asked
            && let Some(tab) = written
        {
            self.front = Front::Tab(tab.id.clone());
        }
        // A closed tab may be on its way back from a reopen.
        if let Front::Tab(id) = &self.front
            && tabs.get(id).is_none()
        {
            self.front = Front::Context;
        }
        if tabs.closed.is_empty() {
            self.closed_open = false;
        }
        self.known = tabs
            .open
            .iter()
            .map(|tab| (tab.id.clone(), tab.version))
            .collect();
        self.seen.retain(|id, _| tabs.get(id).is_some());
        if let Front::Tab(id) = &self.front
            && let Some(version) = self.known.get(id)
        {
            self.seen.insert(id.clone(), *version);
        }
    }

    /// Brings `tab` to the front and counts its version as seen.
    pub(crate) fn show(&mut self, tab: &RailTab) {
        self.front = Front::Tab(tab.id.clone());
        self.seen.insert(tab.id.clone(), tab.version);
        self.closed_open = false;
    }

    /// Whether the agent wrote `tab` since the person last had it in front.
    pub(crate) fn unseen(&self, tab: &RailTab) -> bool {
        self.front != Front::Tab(tab.id.clone()) && self.seen.get(&tab.id) != Some(&tab.version)
    }

    /// Records closing `id` at `now`, for its undo.
    pub(crate) fn closed(&mut self, id: &str, now: Instant) {
        if self.front == Front::Tab(id.to_owned()) {
            self.front = Front::Context;
        }
        self.undo = Some((id.to_owned(), now));
    }

    /// The tab whose close may still be undone at `now`.
    pub(crate) fn undoable(&self, now: Instant) -> Option<&str> {
        self.undo
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < UNDO)
            .map(|(id, _)| id.as_str())
    }

    /// Forgets the close on offer, once undone.
    pub(crate) fn undone(&mut self) {
        self.undo = None;
    }
}

#[cfg(test)]
mod tests;

/// Follows the transcript's tabs and stops the components of tabs no longer
/// open, or open with other source.
pub(crate) fn retain(
    ui: &mut TabsUi,
    widgets: &mut super::widgets::State,
    transcript: &sheprd_chat_protocol::Transcript,
) {
    let tabs = &transcript.rail_tabs;
    ui.sync(tabs);
    widgets.luau.retain(|at, source| {
        !is_tab(at)
            || tabs
                .open
                .iter()
                .any(|tab| key(&tab.id) == at && *tab.source == *source)
    });
}
