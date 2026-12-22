//! One step from one transcript to the next, and the reducer every side runs.

use serde::{Deserialize, Serialize};

use crate::{
    Activity, ConfigOption, Entry, EntryId, EntryKind, Error, Harnesses, MAX_ACTIVITIES,
    MAX_PULL_REQUESTS, Modes, Permission, PermissionId, PlanEntry, PullRequest, Queued, Result,
    SessionInfo, SlashCommand, Status, Transcript, Turn, Usage, valid_question_answers,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "change")]
pub enum Change {
    Inbox {
        state: crate::inbox::State,
    },
    /// A new entry after every existing one.
    Push {
        entry: Entry,
    },
    /// More text for a user, agent, thought, or notice entry.
    Append {
        id: EntryId,
        text: String,
    },
    /// An entry's new content, such as a tool call after an update.
    Replace {
        entry: Entry,
    },
    /// Entries before `before` were dropped to keep the transcript bounded.
    Truncate {
        before: EntryId,
    },
    Status {
        status: Status,
    },
    PermissionAsked {
        permission: Permission,
    },
    /// The request was answered or withdrawn, from whichever client.
    PermissionResolved {
        id: PermissionId,
    },
    Plan {
        plan: Vec<PlanEntry>,
    },
    Modes {
        modes: Option<Modes>,
    },
    CurrentMode {
        id: String,
    },
    Options {
        options: Vec<ConfigOption>,
    },
    /// A prompt turn started, or the running one ended.
    Turn {
        turn: Option<Turn>,
    },
    Queue {
        queued: Vec<Queued>,
    },
    Clients {
        count: u32,
    },
    Session {
        session: Option<SessionInfo>,
    },
    Commands {
        commands: Vec<SlashCommand>,
    },
    Usage {
        usage: Option<Usage>,
    },
    /// Permission requests are now answered without asking, or asked again.
    AutoAccept {
        on: bool,
    },
    /// A sub-agent or background shell started, or what is known of one
    /// changed; it replaces the activity with the same call id.
    Activity {
        activity: Activity,
    },
    /// The agents the chat may still switch to, or `None` once it may not.
    Harnesses {
        harnesses: Option<Harnesses>,
    },
    /// The agent worked on a pull request: it is added, or what it did is
    /// added to the one with the same repository and number.
    PullRequest {
        pull_request: PullRequest,
    },
    /// A user entry already pushed turns out to be another agent's brief.
    Brief {
        brief: crate::Brief,
    },
    /// The thread's segments changed: an agent took over, or its session
    /// or model is now known.
    Thread {
        thread: crate::thread::Thread,
    },
    /// A composer changed the chat's unsent text (revision 7).
    Draft {
        draft: crate::Draft,
    },
    /// Agent authentication state changed (revision 9).
    Auth {
        auth: Option<crate::AuthPrompt>,
    },
    /// An agent added or updated a panel in the chat right sidebar (revision 10).
    RailPanelUpsert {
        panel: Box<crate::RailPanel>,
    },
    /// An agent removed a panel from the chat right sidebar (revision 10).
    RailPanelRemove {
        id: String,
    },
    /// The worktree's shared right-sidebar panels changed (revision 11).
    WorktreeRailPanels {
        panels: Vec<crate::WorktreeRailPanel>,
    },
    /// The agent wrote a tab in the chat right sidebar (revision 19).
    RailTabWrite {
        tab: Box<crate::RailTab>,
    },
    /// The person closed a tab (revision 19).
    RailTabClose {
        id: String,
    },
    /// The person opened a closed tab again (revision 19).
    RailTabReopen {
        id: String,
    },
    /// The person turned the tabs on or off (revision 19).
    RailTabsOn {
        on: bool,
    },
}

impl Transcript {
    /// Applies `change`, or leaves the transcript as it was and reports why it
    /// does not fit.
    pub fn apply(&mut self, change: &Change) -> Result<()> {
        if let Change::Push { entry } | Change::Replace { entry } = change
            && let EntryKind::Notice { answers, .. } = &entry.kind
            && !valid_question_answers(answers)
        {
            return Err(Error::QuestionAnswersLimit(entry.id));
        }
        match change {
            Change::Inbox { state } => self.inbox = Some(*state),
            Change::Push { entry } => {
                if let Some(last) = self.last_entry_id()
                    && entry.id <= last
                {
                    return Err(Error::EntryOrder { id: entry.id, last });
                }
                if matches!(entry.kind, EntryKind::User { .. })
                    && let Some(task) = self.delegation.as_mut()
                    && std::mem::replace(&mut task.prompted, true)
                {
                    self.delegation = None;
                }
                self.entries.push(entry.clone());
            }
            Change::Append { id, text } => {
                let index = self.position(*id).ok_or(Error::UnknownEntry(*id))?;
                self.entries[index]
                    .kind
                    .text_mut()
                    .ok_or(Error::NotText(*id))?
                    .push_str(text);
            }
            Change::Replace { entry } => {
                let index = self
                    .position(entry.id)
                    .ok_or(Error::UnknownEntry(entry.id))?;
                self.entries[index] = entry.clone();
            }
            Change::Truncate { before } => {
                let keep = self.entries.partition_point(|entry| entry.id < *before);
                if keep > 0 {
                    self.entries.drain(..keep);
                    self.truncated = true;
                }
                self.drop_briefs_before(*before);
            }
            Change::Status { status } => self.status = status.clone(),
            Change::PermissionAsked { permission } => {
                if self
                    .permissions
                    .iter()
                    .any(|known| known.id == permission.id)
                {
                    return Err(Error::DuplicatePermission(permission.id));
                }
                self.permissions.push(permission.clone());
            }
            Change::PermissionResolved { id } => {
                let index = self
                    .permissions
                    .iter()
                    .position(|permission| permission.id == *id)
                    .ok_or(Error::UnknownPermission(*id))?;
                self.permissions.remove(index);
            }
            Change::Plan { plan } => self.plan.clone_from(plan),
            Change::Modes { modes } => self.modes.clone_from(modes),
            Change::CurrentMode { id } => {
                self.modes
                    .as_mut()
                    .ok_or(Error::NoModes)?
                    .current
                    .clone_from(id);
            }
            Change::Options { options } => self.options.clone_from(options),
            Change::Turn { turn } => self.turn = *turn,
            Change::Queue { queued } => self.queued.clone_from(queued),
            Change::Clients { count } => self.clients = *count,
            Change::Session { session } => self.session.clone_from(session),
            Change::Commands { commands } => self.commands.clone_from(commands),
            Change::Usage { usage } => self.usage.clone_from(usage),
            Change::AutoAccept { on } => self.auto_accept = *on,
            Change::Activity { activity } => self.record(activity)?,
            Change::Harnesses { harnesses } => self.harnesses.clone_from(harnesses),
            Change::PullRequest { pull_request } => self.add_pull_request(pull_request)?,
            Change::Brief { brief } => self.add_brief(*brief)?,
            Change::Thread { thread } => {
                thread.validate()?;
                self.thread = Some(thread.clone());
            }
            Change::Draft { draft } => self.draft = Some(draft.clone()),
            Change::Auth { auth } => self.auth.clone_from(auth),
            Change::RailPanelUpsert { panel } => self.upsert_rail_panel(panel)?,
            Change::RailPanelRemove { id } => {
                self.rail_panels.retain(|panel| panel.id != *id);
            }
            Change::WorktreeRailPanels { panels } => {
                if panels.len() > crate::MAX_WORKTREE_RAIL_PANELS {
                    return Err(Error::RailPanelLimit);
                }
                for entry in panels {
                    entry.validate()?;
                }
                self.worktree_rail_panels.clone_from(panels);
            }
            Change::RailTabWrite { tab } => self.rail_tabs.write(tab)?,
            Change::RailTabClose { id } => self.rail_tabs.close(id),
            Change::RailTabReopen { id } => self.rail_tabs.reopen(id)?,
            Change::RailTabsOn { on } => self.rail_tabs.on = *on,
        }
        Ok(())
    }

    /// Inserts or replaces an agent-authored rail panel by its stable `id`.
    fn upsert_rail_panel(&mut self, panel: &crate::RailPanel) -> Result<()> {
        panel.validate()?;
        if let Some(existing) = self
            .rail_panels
            .iter_mut()
            .find(|existing| existing.id == panel.id)
        {
            existing.clone_from(panel);
            return Ok(());
        }
        if self.rail_panels.len() >= crate::MAX_RAIL_PANELS {
            return Err(Error::RailPanelLimit);
        }
        self.rail_panels.push(panel.clone());
        Ok(())
    }

    /// Adds `pull`, or its actions to the one already kept.
    fn add_pull_request(&mut self, pull: &PullRequest) -> Result<()> {
        if !pull.fits() {
            return Err(Error::PullRequest);
        }
        if let Some(known) = self.pull_requests.iter_mut().find(|known| known.is(pull)) {
            known.record(&pull.actions);
            return Ok(());
        }
        if self.pull_requests.len() >= MAX_PULL_REQUESTS {
            return Err(Error::PullRequestLimit);
        }
        self.pull_requests.push(pull.clone());
        Ok(())
    }

    /// Replaces the activity with the same call id, or adds it, making room
    /// by dropping the oldest that has ended.
    fn record(&mut self, activity: &Activity) -> Result<()> {
        if !activity.fits() {
            return Err(Error::ActivityText);
        }
        if let Some(known) = self
            .activities
            .iter_mut()
            .find(|known| known.call_id == activity.call_id)
        {
            known.clone_from(activity);
            return Ok(());
        }
        if self.activities.len() >= MAX_ACTIVITIES {
            let ended = self
                .activities
                .iter()
                .position(|known| !known.is_running())
                .ok_or(Error::ActivityLimit)?;
            self.activities.remove(ended);
        }
        self.activities.push(activity.clone());
        Ok(())
    }
}
