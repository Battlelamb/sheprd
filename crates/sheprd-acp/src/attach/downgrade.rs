//! What a client of an earlier protocol revision is sent instead of a change
//! it cannot decode, which would otherwise end its connection.
//!
//! Every change moves the client's cursor by one, and a client takes a
//! change only right after the one before it, so an unknown change cannot
//! simply be left out. It is replaced with one the client knows that alters
//! nothing: the attached-client count, as it already stands.
//!
//! An entry kind the client cannot decode is sent as the notice it stands
//! for, in snapshots and in the changes that carry entries.

use sheprd_chat_protocol::{
    Change, Entry, EntryKind, PullRequest, PullRequestAction, REVISION, ServerMessage, Transcript,
};

/// The revision that added `Change::PullRequest`.
const PULL_REQUESTS: u32 = 3;
/// The revision that added threads: `Change::Thread`, `Transcript::thread`,
/// and `EntryKind::Handoff`.
const THREADS: u32 = 5;
/// The revision that added guests: `Permission::guest`,
/// `EntryKind::User::guest`, and `Queued::guest`.
const GUESTS: u32 = 6;
/// The revision that added drafts: `Change::Draft` and `Transcript::draft`.
const DRAFTS: u32 = 7;
/// The revision that added history pagination: `Command::LoadHistory` and
/// `ServerMessage::History`.
const HISTORY: u32 = 8;
/// The revision that added interactive agent authentication: `Change::Auth`,
/// `Transcript::auth`, `Command::StartAuth`, `Command::SubmitAuthCode`, and
/// `Command::CancelAuth`.
const AUTH: u32 = 9;
/// The revision that added agent-authored right-sidebar panels.
const RAIL_PANELS: u32 = 10;
/// The revision that added worktree-scoped right-sidebar panels.
const WORKTREE_RAIL_PANELS: u32 = 11;
/// The revision that added `PullRequestAction::Viewed`. A client before it
/// reads that as an action it does not know, and so a pull request the
/// agent only read as one it works on, which an automation may then run for.
const VIEWED: u32 = 12;
/// The revision that added the conversation's outline: `Command::LoadOutline`
/// and `ServerMessage::Outline`.
const OUTLINE: u32 = 13;
/// The revision that added live rail buttons: `RailButton::when` and
/// `RailAction::MergePullRequest`, which an earlier client's panel would not
/// decode, so they are left out of its panels.
const LIVE_BUTTONS: u32 = 15;
/// The revision that added entry-level delta snapshots (`ServerMessage::DeltaSnapshot`).
const DELTA_SNAPSHOT: u32 = 16;
/// The revision that added tabs in the chat right sidebar.
const RAIL_TABS: u32 = 19;

#[derive(Debug)]
pub(crate) struct Downgrade {
    pub(super) inbox: bool,
    /// The client asked for interactive agent auth prompts whatever its revision.
    auth: bool,
    /// The attached-client count the client holds, known from its snapshot.
    clients: Option<u32>,
    /// The client asked for drafts whatever its revision.
    drafts: bool,
    /// The client opted into lazy content-addressed media (`ServerMessage::Media`).
    lazy_media: bool,
    revision: u32,
    /// The client asked for pull requests only read whatever its revision.
    viewed: bool,
}

impl Downgrade {
    pub(crate) fn new(revision: u32, drafts: bool, auth: bool, viewed: bool) -> Self {
        Self {
            auth: auth || revision >= AUTH,
            clients: None,
            inbox: false,
            drafts: drafts || revision >= DRAFTS,
            lazy_media: false,
            revision,
            viewed: viewed || revision >= VIEWED,
        }
    }

    pub(crate) fn with_lazy_media(mut self, lazy_media: bool) -> Self {
        self.lazy_media = lazy_media;
        self
    }

    /// Whether the client reads everything this program sends.
    pub(crate) fn current(&self) -> bool {
        self.revision >= REVISION
    }

    /// Whether the client decodes `ServerMessage::DeltaSnapshot` (revision 16+).
    pub(crate) fn supports_delta(&self) -> bool {
        self.revision >= DELTA_SNAPSHOT
    }

    /// `message` as the client can read it, or `None` when it cannot be put
    /// so, which ends the connection; the client then reconnects for a
    /// snapshot.
    pub(crate) fn message(&mut self, message: ServerMessage) -> Option<ServerMessage> {
        if !self.lazy_media && matches!(message, ServerMessage::Media { .. }) {
            return None;
        }
        if self.current() {
            return Some(message);
        }
        match message {
            ServerMessage::Snapshot {
                cursor,
                mut transcript,
            } => {
                self.clients = Some(transcript.clients);
                if !self.inbox {
                    transcript.inbox = None;
                }
                if self.revision < THREADS {
                    before_threads(&mut transcript);
                }
                if self.revision < GUESTS {
                    before_guests(&mut transcript);
                }
                if !self.drafts {
                    transcript.draft = None;
                }
                if !self.auth {
                    transcript.auth = None;
                }
                if self.revision < RAIL_PANELS {
                    transcript.rail_panels.clear();
                } else if self.revision < LIVE_BUTTONS {
                    for panel in &mut transcript.rail_panels {
                        panel.without_live_buttons();
                    }
                }
                if self.revision < WORKTREE_RAIL_PANELS {
                    transcript.worktree_rail_panels.clear();
                } else if self.revision < LIVE_BUTTONS {
                    for shared in &mut transcript.worktree_rail_panels {
                        shared.panel.without_live_buttons();
                    }
                }
                if self.revision < RAIL_TABS {
                    transcript.rail_tabs = sheprd_chat_protocol::RailTabs::default();
                }
                if !self.viewed {
                    transcript.pull_requests.retain_mut(without_viewed);
                }
                Some(ServerMessage::Snapshot { cursor, transcript })
            }
            ServerMessage::Change { change, cursor } => {
                let change = match change {
                    Change::PullRequest { mut pull_request }
                        if !self.viewed && self.revision >= PULL_REQUESTS =>
                    {
                        if without_viewed(&mut pull_request) {
                            Change::PullRequest { pull_request }
                        } else {
                            Change::Clients {
                                count: self.clients?,
                            }
                        }
                    }
                    Change::Clients { count } => {
                        self.clients = Some(count);
                        Change::Clients { count }
                    }
                    change @ Change::Inbox { .. } if self.inbox => change,
                    change @ Change::Draft { .. } if self.drafts => change,
                    change @ Change::Auth { .. } if self.auth => change,
                    change if self.revision < since(&change) => Change::Clients {
                        count: self.clients?,
                    },
                    Change::Push { entry } if self.revision < THREADS => Change::Push {
                        entry: entry_before_threads(entry),
                    },
                    Change::Replace { entry } if self.revision < THREADS => Change::Replace {
                        entry: entry_before_threads(entry),
                    },
                    Change::RailPanelUpsert { mut panel } if self.revision < LIVE_BUTTONS => {
                        panel.without_live_buttons();
                        Change::RailPanelUpsert { panel }
                    }
                    Change::WorktreeRailPanels { mut panels } if self.revision < LIVE_BUTTONS => {
                        for shared in &mut panels {
                            shared.panel.without_live_buttons();
                        }
                        Change::WorktreeRailPanels { panels }
                    }
                    change => change,
                };
                let change = if self.revision < GUESTS {
                    change_before_guests(change)
                } else {
                    change
                };
                Some(ServerMessage::Change { change, cursor })
            }
            ServerMessage::DeltaSnapshot(_) if self.revision < DELTA_SNAPSHOT => None,
            ServerMessage::History { .. } if self.revision < HISTORY => None,
            ServerMessage::Outline { .. } if self.revision < OUTLINE => None,
            message => Some(message),
        }
    }
}

/// The revision that added `change`.
fn since(change: &Change) -> u32 {
    match change {
        Change::Inbox { .. } => 18,
        Change::Activity { .. } => 1,
        Change::Harnesses { .. } => 2,
        Change::PullRequest { .. } => PULL_REQUESTS,
        Change::Brief { .. } => 4,
        Change::Thread { .. } => THREADS,
        Change::Draft { .. } => DRAFTS,
        Change::Auth { .. } => AUTH,
        Change::RailPanelUpsert { .. } | Change::RailPanelRemove { .. } => RAIL_PANELS,
        Change::WorktreeRailPanels { .. } => WORKTREE_RAIL_PANELS,
        Change::RailTabWrite { .. }
        | Change::RailTabClose { .. }
        | Change::RailTabReopen { .. }
        | Change::RailTabsOn { .. } => RAIL_TABS,
        _ => 0,
    }
}

/// Takes the reading of `pull` out of what was done to it; whether the
/// agent did anything else, or it was only named.
fn without_viewed(pull: &mut PullRequest) -> bool {
    let listed = !pull.only_viewed();
    pull.actions
        .retain(|action| *action != PullRequestAction::Viewed);
    listed
}

/// `transcript` as a client before threads reads it.
fn before_threads(transcript: &mut Transcript) {
    transcript.thread = None;
    for entry in &mut transcript.entries {
        if let EntryKind::Handoff(handoff) = &entry.kind {
            entry.kind = handoff.as_notice();
        }
    }
}

fn entry_before_threads(entry: Entry) -> Entry {
    match &entry.kind {
        EntryKind::Handoff(handoff) => Entry {
            id: entry.id,
            kind: handoff.as_notice(),
        },
        _ => entry,
    }
}

/// `transcript` as a client before guests reads it: a guest's words are
/// named in their text, so they never pass for the person's.
fn before_guests(transcript: &mut Transcript) {
    for entry in &mut transcript.entries {
        name_guest(&mut entry.kind);
    }
    for queued in &mut transcript.queued {
        name_queued(queued);
    }
}

fn change_before_guests(change: Change) -> Change {
    match change {
        Change::Push { mut entry } => {
            name_guest(&mut entry.kind);
            Change::Push { entry }
        }
        Change::Replace { mut entry } => {
            name_guest(&mut entry.kind);
            Change::Replace { entry }
        }
        Change::Queue { mut queued } => {
            queued.iter_mut().for_each(name_queued);
            Change::Queue { queued }
        }
        change => change,
    }
}

fn name_guest(kind: &mut EntryKind) {
    if let EntryKind::User { guest, text, .. } = kind
        && let Some(guest) = guest.take()
    {
        *text = format!("{}: {text}", guest.label());
    }
}

fn name_queued(queued: &mut sheprd_chat_protocol::Queued) {
    if let Some(guest) = queued.guest.take() {
        queued.text = format!("{}: {}", guest.label(), queued.text);
    }
}

#[cfg(test)]
mod tests;
