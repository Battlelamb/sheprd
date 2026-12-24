//! What one chat's rail shows of the agent's tabs: which tab is in front,
//! the empty tab **+** opened until the agent writes one, which versions the
//! person has seen, and the last close they may undo. The tabs themselves
//! are in the transcript ([`RailTabs`]).

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::ScrollHandle;
use sheprd_chat_protocol::{
    ClientMessage, Command, CommandId, EntryId, RailTab, RailTabs, Rejection, sha256_hex,
};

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
    /// The empty tab **+** opened.
    Blank,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TabsUi {
    pub(crate) front: Front,
    /// Whether the empty tab is in the row, until the agent writes one.
    pub(crate) blank: bool,
    /// Whether the list of closed tabs is open.
    pub(crate) closed_open: bool,
    /// The tab just closed and when, while it may be undone.
    undo: Option<(String, Instant)>,
    /// The version of each tab the person last had in front.
    seen: HashMap<String, u32>,
    /// Each tab's version at the last sync, open or closed, to tell what the
    /// agent wrote from what the person reopened.
    known: HashMap<String, u32>,
    /// The command turning the tabs on for **+**, until it is answered.
    asking: Option<CommandId>,
    /// The closed tab brought to the front, until the program reopens it.
    reopening: Option<String>,
    /// The tabs asked to close, until the program closes them.
    closing: HashSet<String>,
    /// How far the row of tabs is scrolled.
    pub(crate) scroll: ScrollHandle,
    /// The place in the row last scrolled to.
    followed: Cell<Option<usize>>,
}

impl TabsUi {
    /// Follows the transcript's tabs: a tab the agent writes fills the empty
    /// one, taking its place in front, a tab in front that closed gives way to
    /// the Context, and what the person had in front counts as seen.
    pub(crate) fn sync(&mut self, tabs: &RailTabs) {
        // A new tab fills the empty one wherever the person is; a new
        // version of an old one only does while the empty one is in front.
        // A closed tab the person reopens is neither.
        let filled = tabs.open.iter().find(|tab| match self.known.get(&tab.id) {
            None => true,
            Some(version) => self.front == Front::Blank && *version != tab.version,
        });
        if self.blank
            && let Some(tab) = filled
        {
            self.blank = false;
            if self.front == Front::Blank {
                self.front = Front::Tab(tab.id.clone());
            }
        }
        if let Some(id) = &self.reopening
            && tabs.open.iter().any(|tab| tab.id == *id)
        {
            self.reopening = None;
        }
        // A tab in front that closed, here or on another client, gives way
        // to the Context, unless it is on its way back from a reopen.
        if let Front::Tab(id) = &self.front
            && !tabs.open.iter().any(|tab| tab.id == *id)
            && !(self.reopening.as_ref() == Some(id) && tabs.get(id).is_some())
        {
            self.front = Front::Context;
        }
        if tabs.closed.is_empty() {
            self.closed_open = false;
        }
        self.known = tabs
            .open
            .iter()
            .chain(&tabs.closed)
            .map(|tab| (tab.id.clone(), tab.version))
            .collect();
        self.closing
            .retain(|id| tabs.open.iter().any(|tab| tab.id == *id));
        self.seen.retain(|id, _| tabs.get(id).is_some());
        if let Front::Tab(id) = &self.front
            && let Some(version) = self.known.get(id)
        {
            self.seen.insert(id.clone(), *version);
        }
    }

    /// Takes the agent publishing `id`, changed or not: the empty tab in
    /// front gives way to it once it is open.
    pub(crate) fn written(&mut self, id: &str, tabs: &RailTabs) {
        if self.front == Front::Blank && tabs.open.iter().any(|tab| tab.id == id) {
            self.blank = false;
            self.front = Front::Tab(id.to_owned());
            if let Some(version) = self.known.get(id) {
                self.seen.insert(id.to_owned(), *version);
            }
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

    /// Opens the empty tab while `command` turns the tabs on.
    pub(crate) fn add_blank(&mut self, command: CommandId) {
        self.show_blank();
        self.asking = Some(command);
    }

    /// Brings the empty tab to the front, opening it if needed.
    pub(crate) fn show_blank(&mut self) {
        self.blank = true;
        self.front = Front::Blank;
        self.closed_open = false;
    }

    /// Closes the empty tab.
    pub(crate) fn close_blank(&mut self) {
        self.blank = false;
        if self.front == Front::Blank {
            self.front = Front::Context;
        }
    }

    /// Scrolls the row to the tab in front, once each time it changes, so its
    /// title and ✕ are in reach in a narrow rail.
    pub(crate) fn follow(&self, tabs: &RailTabs) {
        let place = match &self.front {
            Front::Context => None,
            Front::Tab(id) => tabs.open.iter().position(|tab| tab.id == *id),
            Front::Blank => Some(tabs.open.len()),
        };
        if self.followed.replace(place) != place
            && let Some(place) = place
        {
            self.scroll.scroll_to_item(place);
        }
    }

    /// The command turning the tabs on for **+**, while unanswered.
    pub(crate) fn asking(&self) -> Option<CommandId> {
        self.asking
    }

    /// Takes the answer to [`Self::asking`]: a refusal drops the empty tab.
    pub(crate) fn answered(&mut self, rejected: Option<Rejection>) {
        self.asking = None;
        if rejected.is_some() {
            self.close_blank();
        }
    }

    /// Brings the closed tab `id` to the front ahead of its reopen.
    pub(crate) fn reopening(&mut self, id: &str) {
        self.closing.remove(id);
        // Reopening undoes the close on offer.
        self.undo = None;
        self.closed_open = false;
        self.front = Front::Tab(id.to_owned());
        self.reopening = Some(id.to_owned());
    }

    /// Records closing `id` at `now`, for its undo.
    pub(crate) fn closed(&mut self, id: &str, now: Instant) {
        if self.front == Front::Tab(id.to_owned()) {
            self.front = Front::Context;
        }
        self.undo = Some((id.to_owned(), now));
    }

    /// Records that the program was asked to close `id`.
    pub(crate) fn close_sent(&mut self, id: &str) {
        self.closing.insert(id.to_owned());
    }

    /// Whether an agent tab is open that was not asked to close.
    pub(crate) fn any_open(&self, tabs: &RailTabs) -> bool {
        tabs.open.iter().any(|tab| !self.closing.contains(&tab.id))
    }

    /// The tab whose close may still be undone at `now`.
    pub(crate) fn undoable(&self, now: Instant) -> Option<&str> {
        self.undo
            .as_ref()
            .filter(|(_, at)| now.saturating_duration_since(*at) < UNDO)
            .map(|(id, _)| id.as_str())
    }
}

/// The Luau of the tabs this client has loaded. The transcript names each
/// tab's version by hash only; the source is fetched with
/// [`Command::LoadRailTab`] when the tab comes to the front.
#[derive(Debug, Default)]
pub(crate) struct Sources {
    /// Each tab's loaded source, under its hash.
    held: HashMap<String, (String, Arc<str>)>,
    /// The hash each tab was asked for, and the command asking.
    asked: HashMap<String, (String, CommandId)>,
    /// The hash each tab could not be loaded at, so it is not asked again.
    failed: HashMap<String, String>,
}

impl Sources {
    /// `tab`'s source, once loaded at its current version.
    pub(crate) fn get(&self, tab: &RailTab) -> Option<&Arc<str>> {
        self.held
            .get(&tab.id)
            .filter(|(hash, _)| *hash == tab.hash)
            .map(|(_, source)| source)
    }

    /// Holds `source` as `tab`'s, as a preview does without a program.
    #[cfg(feature = "integration-test")]
    pub(crate) fn hold(&mut self, tab: &RailTab, source: &str) {
        self.held
            .insert(tab.id.clone(), (tab.hash.clone(), Arc::from(source)));
    }

    /// Whether `tab`'s current version could not be loaded.
    pub(crate) fn failed(&self, tab: &RailTab) -> bool {
        self.failed.get(&tab.id) == Some(&tab.hash)
    }

    /// The command loading `tab`, unless it is loaded, asked for, or failed.
    pub(crate) fn request(&mut self, tab: &RailTab) -> Option<ClientMessage> {
        let asked = self.asked.get(&tab.id).map(|(hash, _)| hash);
        if self.get(tab).is_some() || self.failed(tab) || asked == Some(&tab.hash) {
            return None;
        }
        let id = CommandId::random();
        self.asked.insert(tab.id.clone(), (tab.hash.clone(), id));
        Some(ClientMessage::Command {
            command: Command::LoadRailTab { id: tab.id.clone() },
            id,
        })
    }

    /// Forgets an ask that could not be sent.
    pub(crate) fn unsent(&mut self, tab: &RailTab) {
        self.asked.remove(&tab.id);
    }

    /// Takes the program's answer: a source that matches its hash, or none.
    pub(crate) fn receive(
        &mut self,
        command: CommandId,
        tab: String,
        hash: String,
        source: Option<String>,
    ) -> bool {
        let asked = self.asked.get(&tab).map(|(hash, id)| (hash.clone(), *id));
        let Some((wanted, _)) = asked.filter(|(_, id)| *id == command) else {
            return false;
        };
        self.asked.remove(&tab);
        match source.filter(|source| hash == wanted && sha256_hex(source.as_bytes()) == hash) {
            Some(source) => {
                self.failed.remove(&tab);
                self.held.insert(tab, (hash, Arc::from(source)));
            }
            None => {
                self.failed.insert(tab, wanted);
            }
        }
        true
    }

    /// Takes the acknowledgement of a load: a refusal fails it. Returns
    /// whether `command` was one.
    pub(crate) fn acked(&mut self, command: CommandId, rejected: Option<Rejection>) -> bool {
        let Some(tab) = self
            .asked
            .iter()
            .find_map(|(tab, (_, id))| (*id == command).then(|| tab.clone()))
        else {
            return false;
        };
        if rejected.is_some()
            && let Some((hash, _)) = self.asked.remove(&tab)
        {
            self.failed.insert(tab, hash);
        }
        true
    }

    /// Forgets the loads a lost connection will not answer.
    pub(crate) fn lost(&mut self) {
        self.asked.clear();
    }

    /// Forgets the tabs the transcript no longer has.
    fn retain(&mut self, tabs: &RailTabs) {
        self.held.retain(|id, _| tabs.get(id).is_some());
        self.asked.retain(|id, _| tabs.get(id).is_some());
        self.failed.retain(|id, _| tabs.get(id).is_some());
    }
}

#[cfg(test)]
mod tests;

/// Follows the transcript's tabs and stops the components of tabs no longer
/// open, or open at a version whose source is not the one running.
pub(crate) fn retain(
    ui: &mut TabsUi,
    written: Option<&str>,
    sources: &mut Sources,
    widgets: &mut super::widgets::State,
    transcript: &sheprd_chat_protocol::Transcript,
) {
    let tabs = &transcript.rail_tabs;
    ui.sync(tabs);
    if let Some(id) = written {
        ui.written(id, tabs);
    }
    sources.retain(tabs);
    widgets.luau.retain(|at, source| {
        !is_tab(at)
            || tabs.open.iter().any(|tab| {
                key(&tab.id) == at && sources.get(tab).is_some_and(|held| **held == *source)
            })
    });
}
