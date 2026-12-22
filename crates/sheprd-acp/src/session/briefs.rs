//! Marking the prompts another agent wrote (`crate::briefs`): the brief the
//! chat was started with, and on a continued session the replayed prompts
//! whose text matches one kept for it.

mod workers;

#[cfg(test)]
pub(super) use workers::deliver;

use std::path::PathBuf;

use sheprd_chat_protocol::{Brief, Change, CommandId, EntryId, EntryKind, MAX_BRIEFS, NoticeLevel};

use super::{Session, Update};
use crate::briefs::{self, Known};

/// The briefs this session looks for.
#[derive(Debug, Default)]
pub(super) struct Briefs {
    /// Where they are kept; `None` keeps nothing, as in tests.
    dir: Option<PathBuf>,
    known: Vec<Known>,
    /// Sent this run and not yet kept for the agent's session.
    unsaved: Vec<u64>,
    /// The chat that started this one with a brief, for this run: it keeps
    /// receiving the pull requests this one works on after the person
    /// speaks here too.
    pub(super) parent: Option<super::pull_requests::Parent>,
    /// Tells the chat that started this one with a brief when it finishes,
    /// asks, or fails.
    reporter: Option<workers::Reporter>,
    /// The queued prompt that holds this chat's own workers' reports.
    reports: Option<CommandId>,
}

/// The chat whose agent started this one.
fn creator() -> Option<sheprd_chat_protocol::EndpointId> {
    std::env::var(sheprd_chat_protocol::EndpointId::CREATOR_ENV)
        .ok()?
        .parse()
        .ok()
}

impl<R: FnMut(Update)> Session<R> {
    /// Unlike a Live Activity, the launching chat need not be in a turn.
    pub(crate) fn link_creator(&mut self) {
        use sheprd_chat_protocol::EndpointId;
        if let Ok(value) = std::env::var(EndpointId::CREATOR_ENV)
            && let Ok(endpoint) = value.parse::<EndpointId>()
        {
            self.transcript.creator = Some(endpoint.chat_target());
        }
    }

    /// Set before accepting subscribers, only for a launch with a brief.
    pub(crate) fn link_delegation(&mut self, text: &str, muted: bool) {
        if muted && let Some(state) = &mut self.transcript.inbox {
            state.push_enabled = Some(false);
        }
        use sheprd_chat_protocol::brief::Delegation;
        let parent = std::env::var(Delegation::ENV)
            .ok()
            .and_then(|value| serde_json::from_str(&value).ok());
        self.delegate(text, parent, creator());
    }

    /// Reports to the chat that started this one with a task but no brief:
    /// the app sends the task as the first prompt, as for a new worktree.
    pub(crate) fn link_task(&mut self) {
        let task = std::env::var(sheprd_chat_protocol::EndpointId::TASK_ENV).ok();
        self.take_task(task, creator());
    }

    /// A continued chat has done its task, or said how it went.
    pub(super) fn take_task(
        &mut self,
        task: Option<String>,
        creator: Option<sheprd_chat_protocol::EndpointId>,
    ) {
        if self.config.load.is_none()
            && let Some(task) = task
            && let Some(creator) = creator
        {
            self.briefs.reporter = Some(workers::Reporter::new(creator, task));
        }
    }

    /// `parent` owns the Live Activity and lists the pull requests: for a
    /// worker's own worker, the chat that began it all. `creator` started
    /// this chat itself, so it is the one waiting to hear how it went.
    pub(super) fn delegate(
        &mut self,
        brief: &str,
        parent: Option<sheprd_chat_protocol::brief::Delegation>,
        creator: Option<sheprd_chat_protocol::EndpointId>,
    ) {
        use sheprd_chat_protocol::brief::{DelegatedTask, label};
        self.briefs.parent = parent
            .as_ref()
            .map(|parent| super::pull_requests::Parent::new(parent.endpoint.clone()));
        self.briefs.reporter = creator.map(|creator| workers::Reporter::new(creator, label(brief)));
        self.transcript.delegation = parent.map(|parent| DelegatedTask::new(parent, brief));
    }

    /// Keeps briefs in `dir`, and marks the continued session's earlier
    /// prompts that were briefs.
    pub(crate) fn keep_briefs(&mut self, dir: PathBuf) {
        if let Some(session) = &self.config.load {
            let file = briefs::load(&dir, session);
            self.briefs.known = file.briefs;
            if self.transcript.creator.is_none() {
                self.transcript.creator = file.creator;
            }
        }
        self.briefs.dir = Some(dir);
        let ids: Vec<EntryId> = self
            .transcript
            .entries
            .iter()
            .map(|entry| entry.id)
            .collect();
        for id in ids {
            if let Some(brief) = self.brief_of(id) {
                if self.transcript.briefs.len() >= MAX_BRIEFS {
                    break;
                }
                self.transcript.briefs.push(brief);
            }
        }
    }

    /// Persist the launch relationship as soon as the agent has a session ID.
    pub(super) fn save_creator(&mut self, session: &str) {
        if let Some(dir) = &self.briefs.dir
            && let Some(creator) = &self.transcript.creator
            && let Err(error) = briefs::save_creator(dir, session, creator)
        {
            self.notice(
                NoticeLevel::Warning,
                format!("A continued chat may lose its creator link: {error}"),
            );
        }
    }

    /// Sends `brief` as the first prompt, like a client's, and marks its
    /// entry once the prompt shows.
    pub(crate) fn brief(&mut self, brief: briefs::Brief) {
        if !self.inherit_budget() {
            return;
        }
        let known = Known::of(&brief.text, brief.from);
        let sum = known.sum;
        self.briefs.known.retain(|kept| kept.sum != known.sum);
        self.briefs.known.push(known);
        self.briefs.unsaved.push(sum);
        if let Err(rejection) = self.prompt(CommandId::random(), brief.text, Vec::new(), None) {
            self.briefs.unsaved.retain(|kept| *kept != sum);
            self.notice(
                NoticeLevel::Warning,
                format!("The brief this chat was started with was not sent: {rejection:?}"),
            );
        }
    }

    /// Makes this a finder's or a quick question's temporary chat, and sends
    /// the search as the
    /// person's own prompt unless the client that started the chat does.
    pub(crate) fn find(&mut self, find: sheprd_chat_protocol::find::Find) {
        self.make_temporary(std::time::Instant::now());
        self.context
            .find(self.config.sheprd.as_deref(), &find.places, find.ask);
        if find.prompt.trim().is_empty() {
            return;
        }
        if let Err(rejection) = self.prompt(CommandId::random(), find.prompt, Vec::new(), None) {
            self.notice(
                NoticeLevel::Warning,
                format!("Your search was not sent: {rejection:?}"),
            );
        }
    }

    /// Marks the user entry `change` pushed or added to when its text is a
    /// known brief's.
    pub(super) fn find_brief(&mut self, change: &Change) {
        if self.briefs.known.is_empty() {
            return;
        }
        let id = match change {
            Change::Push { entry } | Change::Replace { entry } => entry.id,
            Change::Append { id, .. } => *id,
            _ => return,
        };
        let Some(brief) = self.brief_of(id) else {
            return;
        };
        if self.transcript.brief(id) == Some(&brief) {
            return;
        }
        if self.transcript.make_room_for_brief() {
            // Clients refuse a mark past the limit and no change takes one
            // away, so they get the marks as they are now.
            self.transcript.briefs.push(brief);
            self.resend_snapshot();
        } else {
            self.emit(Change::Brief { brief });
        }
        self.save_brief(id);
    }

    /// The brief entry `id` is, if it is a prompt whose text is a known one's.
    fn brief_of(&self, id: EntryId) -> Option<Brief> {
        let EntryKind::User { text, .. } = &self.transcript.entry(id)?.kind else {
            return None;
        };
        let sum = briefs::checksum(text);
        let known = self.briefs.known.iter().find(|known| known.sum == sum)?;
        Some(Brief {
            entry: id,
            from: known.from,
        })
    }

    /// Keeps a brief sent this run for the agent's session, so continuing it
    /// marks the prompt again.
    fn save_brief(&mut self, id: EntryId) {
        let Some(EntryKind::User { text, .. }) = self.transcript.entry(id).map(|entry| &entry.kind)
        else {
            return;
        };
        let sum = briefs::checksum(text);
        let (Some(dir), Some(session)) = (&self.briefs.dir, &self.acp_session) else {
            return;
        };
        if !self.briefs.unsaved.contains(&sum) {
            return;
        }
        let Some(known) = self
            .briefs
            .known
            .iter()
            .find(|known| known.sum == sum)
            .cloned()
        else {
            return;
        };
        let saved = briefs::save(dir, &session.0, known);
        self.briefs.unsaved.retain(|unsaved| *unsaved != sum);
        if let Err(error) = saved {
            self.notice(
                NoticeLevel::Warning,
                format!("A continued chat will show the brief as a prompt: {error}"),
            );
        }
    }
}
