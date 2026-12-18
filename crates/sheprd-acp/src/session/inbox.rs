//! Serialized on the same thread as prompts, queue edits and approvals.
//! No session state, commands or authority are restored into a new chat.
use super::{Session, Update, now_ms};
use sheprd_chat_protocol::{
    Change, CommandId, EntryKind, NoticeLevel, Rejection, Standing, Status,
    inbox::{self, Action, Edit, State, Ticket},
};
use std::time::{Duration, Instant};

mod recovery;

#[derive(Default)]
pub(super) struct Local {
    pub(super) stopping: bool,
    failure: Option<recovery::QuotaFailure>,
    confirmation: Option<recovery::Confirmation>,
    pub(super) next: Option<Instant>,
    ticket: Option<Ticket>,
    // An acknowledged release still consumes capacity while its prompt runs.
    running: Option<Ticket>,
    undo: Option<(State, bool)>,
    reset_snooze: bool,
    continuing: bool,
}

fn wakes(change: &Change) -> bool {
    match change {
        Change::PermissionAsked { .. }
        | Change::Queue { .. }
        | Change::Turn { turn: Some(_) }
        | Change::Auth { auth: Some(_) }
        | Change::Status {
            status: Status::Failed { .. } | Status::Exited { .. },
        } => true,
        Change::Push { entry } => matches!(
            &entry.kind,
            EntryKind::User { .. }
                | EntryKind::Agent { .. }
                | EntryKind::Notice {
                    level: NoticeLevel::Error,
                    ..
                }
                | EntryKind::Handoff(_)
        ),
        _ => false,
    }
}
fn eligible(at: u64, now: u64) -> bool {
    at > now && at - now <= inbox::MAX_DELAY_MS
}

impl<R: FnMut(Update)> Session<R> {
    fn publish_inbox(&mut self, mut state: State) {
        self.dismiss_failover();
        if !state.limited {
            self.inbox.failure = None;
        }
        if !state.scheduled {
            self.inbox.ticket = None;
        }
        if state.until_ms.is_none() {
            self.inbox.reset_snooze = false;
        }
        self.inbox.next = (state.scheduled || state.until_ms.is_some())
            .then(|| Instant::now() + Duration::from_secs(1));
        state.revision += 1;
        self.emit(Change::Inbox { state });
    }
    pub(super) fn inbox_settings_requested(&mut self) {
        if let Some(mut state) = self.transcript.inbox.filter(|s| s.limited) {
            // Invalidate confirmation snapshots as soon as the request is accepted.
            // Even a rejected settings change must never revive the old consent.
            state.scheduled = false;
            self.inbox.undo = None;
            self.publish_inbox(state);
        }
    }

    pub(super) fn observe_inbox(&mut self, change: &Change) {
        if let Some(pending) = &self.inbox.confirmation {
            // Our own question must leave the reset alternative intact.
            if matches!(change, Change::PermissionAsked { permission } if permission.id == pending.id)
            {
                return;
            }
            if matches!(
                change,
                Change::Draft { .. }
                    | Change::AutoAccept { .. }
                    | Change::CurrentMode { .. }
                    | Change::Options { .. }
                    | Change::PermissionResolved { .. }
            ) {
                self.dismiss_failover();
            }
        }
        if matches!(
            change,
            Change::Turn { turn: None }
                | Change::Status {
                    status: Status::Failed { .. } | Status::Exited { .. }
                }
        ) {
            self.inbox.running = None;
        }
        let Some(mut state) = self.transcript.inbox else {
            return;
        };
        let typing = matches!(change, Change::Draft { draft } if !draft.text.is_empty());
        if wakes(change)
            || (typing && (state.scheduled || state.deferred()))
            || (state.scheduled
                && matches!(
                    change,
                    Change::AutoAccept { .. } | Change::CurrentMode { .. } | Change::Options { .. }
                ))
        {
            self.inbox.undo = None;
            if matches!(change, Change::Push { entry } if matches!(entry.kind, EntryKind::User { .. }))
            {
                self.inbox.continuing = false;
            }
            // A selection made before new input must not hide the new input.
            state = state.reset(state.session, state.revision);
            self.publish_inbox(state);
        }
    }
    pub(super) fn quota(&mut self, reset: Option<u64>, new: bool) {
        let Some(mut state) = self.transcript.inbox else {
            return;
        };
        let reset = reset.filter(|r| eligible(*r, now_ms()));
        if !new && (!state.limited || state.reset_ms == reset) {
            return;
        }
        state.changed = !new;
        state.reset_ms = reset;
        state.limited = true;
        state.expired = false;
        state.scheduled = false;
        state.attempted = self.inbox.continuing || state.attempted;
        if self.inbox.reset_snooze || new {
            state.until_ms = None;
            state.settled = false;
        }
        self.inbox.undo = None;
        self.publish_inbox(state);
    }

    fn inbox_quiet(&self) -> bool {
        self.ready
            && !self.transcript.read_only
            && self.acp_session.is_some()
            && self.turn.is_none()
            && self.transcript.standing() == Standing::Idle
            && !self.carrying()
            && self.transcript.queued.is_empty()
            && self.transcript.still_running() == 0
            && self
                .transcript
                .draft
                .as_ref()
                .is_none_or(|d| d.text.is_empty())
            && self.pending_switch.is_none()
            && self.pending_model.is_none()
            && !self.pending.values().any(super::Pending::changes_settings)
            && self.transcript.permissions.is_empty()
    }

    pub(super) fn edit_inbox(&mut self, edit: Edit) -> Result<(), Rejection> {
        self.edit_inbox_at(edit, now_ms(), inbox::directory)
    }

    pub(super) fn edit_inbox_at(
        &mut self,
        edit: Edit,
        now: u64,
        directory: impl FnOnce() -> Option<std::path::PathBuf>,
    ) -> Result<(), Rejection> {
        let mut s = self
            .transcript
            .inbox
            .filter(|s| s.accepts(edit))
            .ok_or(Rejection::NotReady)?;
        let before = (s, self.inbox.reset_snooze);
        let can_defer = matches!(
            self.transcript.standing(),
            Standing::Idle | Standing::Working
        ) && self.transcript.permissions.is_empty()
            && !s.scheduled
            && !s.deferred();
        match edit.action {
            Action::RequestFailover(target) if edit.until_ms.is_none() => {
                return self.request_failover(s, target);
            }
            Action::MutePush | Action::UnmutePush => {
                let enabled = Some(edit.action == Action::UnmutePush);
                if s.push_enabled == enabled {
                    return Ok(());
                }
                s.push_enabled = enabled;
            }
            Action::Settle if can_defer && self.inbox_quiet() && !s.limited => s.settled = true,
            Action::Snooze if can_defer => {
                s.until_ms = Some(
                    edit.until_ms
                        .filter(|t| eligible(*t, now))
                        .ok_or(Rejection::NotReady)?,
                );
            }
            Action::UntilReset if can_defer && s.limited && s.reset_ms == edit.until_ms => {
                s.until_ms = Some(
                    s.reset_ms
                        .filter(|t| eligible(*t, now))
                        .ok_or(Rejection::NotReady)?,
                );
                self.inbox.reset_snooze = true;
            }
            Action::Wake if s.deferred() => {
                s.until_ms = None;
                s.settled = false;
            }
            Action::Undo => {
                let (prev, reset_snooze) = self
                    .inbox
                    .undo
                    .filter(|(p, _)| {
                        p.session == s.session
                            && p.revision + 1 == s.revision
                            && p.until_ms.is_none_or(|t| eligible(t, now))
                    })
                    .ok_or(Rejection::NotReady)?;
                s.until_ms = prev.until_ms;
                s.settled = prev.settled;
                self.inbox.reset_snooze = reset_snooze;
            }
            Action::Resume
                if s.limited
                    && !s.attempted
                    && !s.scheduled
                    && !s.deferred()
                    && self.inbox_quiet()
                    && edit.until_ms == s.reset_ms =>
            {
                let at = s.reset_ms.ok_or(Rejection::NotReady)?;
                let dir = directory().ok_or(Rejection::Unsupported)?;
                self.inbox.ticket =
                    Some(Ticket::arm(&dir, now, at).map_err(|_| Rejection::Unsupported)?);
                s.scheduled = true;
                s.changed = false;
            }
            Action::Cancel if s.scheduled => s.scheduled = false,
            Action::ResumeNow
                if s.limited
                    && !s.attempted
                    && !s.scheduled
                    && !s.deferred()
                    && edit.until_ms == s.reset_ms
                    && self.inbox_quiet()
                    && s.reset_ms.is_some_and(|at| at <= now) =>
            {
                return self.continue_once(s);
            }
            _ => return Err(Rejection::NotReady),
        }
        // A generic Undo from the control socket must never change delivery.
        // Mobile bulk undo sends the explicit inverse with the new revision.
        self.inbox.undo = matches!(
            edit.action,
            Action::Settle | Action::Wake | Action::Snooze | Action::UntilReset
        )
        .then_some(before);
        self.publish_inbox(s);
        Ok(())
    }

    fn continue_once(&mut self, mut s: State) -> Result<(), Rejection> {
        let ticket = self.inbox.ticket.take();
        s.scheduled = false;
        s.attempted = true;
        s.limited = false;
        s.until_ms = None;
        self.inbox.undo = None;
        self.publish_inbox(s);
        let instruction = "Continue the task interrupted by the usage limit from where you stopped. \
                           Check existing progress before taking further actions.";
        let result = self.prompt(CommandId::random(), instruction.into(), vec![], None);
        if self.turn.is_some() {
            self.inbox.running = ticket;
        }
        self.inbox.continuing = true;
        result
    }

    pub(super) fn poll_inbox(&mut self, now: Instant) {
        if self.inbox.next.is_none_or(|next| now < next) {
            return;
        }
        self.inbox.next = Some(now + Duration::from_secs(1));
        self.poll_recovery_at(now_ms());
    }
    pub(super) fn poll_recovery_at(&mut self, wall: u64) {
        let Some(mut s) = self.transcript.inbox else {
            return;
        };
        if s.until_ms.is_some_and(|at| at <= wall) {
            s.until_ms = None;
            self.inbox.undo = None;
            self.publish_inbox(s);
        } else if s.scheduled
            && let Some(at) = s.reset_ms
            && at <= wall
        {
            if wall - at > inbox::GRACE_MS || !self.inbox_quiet() {
                s.scheduled = false;
                s.expired = true;
                self.publish_inbox(s);
            } else if self
                .inbox
                .ticket
                .as_ref()
                .is_some_and(|ticket| ticket.released(wall))
                && self.continue_once(s).is_err()
            {
                s.revision += 1;
                s.scheduled = false;
                s.expired = true;
                s.attempted = true;
                self.publish_inbox(s);
            }
        }
    }
}
