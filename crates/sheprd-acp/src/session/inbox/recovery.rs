//! A quota decision can offer a switch. Only an explicit, live answer can
//! execute it. Neither path has a prompt, attachments or a replay operation.
use super::{Session, State, Update};
use acp::v1 as wire;
use sheprd_chat_protocol::{
    Agent, Change, CommandId, Harnesses, NoticeLevel, Permission, PermissionId, PermissionKind,
    PermissionOption, Rejection,
};

#[derive(Clone, Copy)]
pub(in crate::session) struct QuotaFailure {
    reset_ms: Option<u64>,
    matched_turn: bool,
}

trait RecoveryPolicy {
    fn permits(&self, failure: QuotaFailure, inbox: State, target: Agent) -> bool;
}

struct OneSwitch;

impl RecoveryPolicy for OneSwitch {
    fn permits(&self, failure: QuotaFailure, inbox: State, target: Agent) -> bool {
        failure.matched_turn
            && target != Agent::Codex
            && inbox.limited
            && !inbox.attempted
            && !inbox.scheduled
            && !inbox.deferred()
    }
}

pub(super) struct Confirmation {
    pub(super) id: PermissionId,
    target: Agent,
    allow: String,
    failure: QuotaFailure,
}

const STAY: &str = "stay-on-codex";

impl<R: FnMut(Update)> Session<R> {
    pub(in crate::session) fn quota_failure(
        &mut self,
        error: Option<&wire::Error>,
    ) -> Option<QuotaFailure> {
        let stopping = std::mem::take(&mut self.inbox.stopping);
        let error = error?;
        let data = error.data.as_ref()?;
        if self.config.harness != Some(Agent::Codex)
            || error.code == wire::Error::auth_required().code
            || data["sheprd_codex_limit"] != true
        {
            return None;
        }
        Some(QuotaFailure {
            reset_ms: data["reset_ms"].as_u64(),
            matched_turn: data["matched_turn"] == true
                && !stopping
                && self.asked.is_empty()
                && self.transcript.permissions.is_empty(),
        })
    }

    pub(in crate::session) fn record_quota_failure(&mut self, failure: QuotaFailure) {
        self.quota(failure.reset_ms, true);
        self.inbox.failure = Some(failure);
    }

    fn check_failover(
        &self,
        policy: &impl RecoveryPolicy,
        failure: QuotaFailure,
        target: Agent,
    ) -> Result<(), Rejection> {
        let state = self.transcript.inbox.ok_or(Rejection::NotReady)?;
        if !policy.permits(failure, state, target)
            || !self.inbox_quiet()
            || self.transcript.auto_accept
            || self.auth_runner.is_some()
            || !self.asked.is_empty()
            || !self.steering.is_empty()
        {
            return Err(Rejection::NotReady);
        }
        let Harnesses { current, available } = self
            .transcript
            .harnesses
            .as_ref()
            .ok_or(Rejection::AgentFixed)?;
        if *current != Some(Agent::Codex) || self.config.harness != *current {
            return Err(Rejection::AgentFixed);
        }
        if !available.contains(&target) {
            return Err(Rejection::AgentMissing);
        }
        Ok(())
    }

    pub(super) fn request_failover(
        &mut self,
        state: State,
        target: Agent,
    ) -> Result<(), Rejection> {
        let failure = self.inbox.failure.ok_or(Rejection::NotReady)?;
        self.check_failover(&OneSwitch, failure, target)?;
        // Spend the offer even if the user declines or the launch fails.
        // This does not consume the separate resume-at-reset allowance.
        self.inbox.failure = None;
        self.inbox.undo = None;
        self.publish_inbox(state);
        self.next_permission += 1;
        let id = PermissionId(self.next_permission);
        // Permission numbers can repeat after a restart. Bind the affirmative
        // option to this particular proposal, even across stale clients.
        let allow = format!("share-with-{target}-{}", CommandId::random().0);
        self.inbox.confirmation = Some(Confirmation {
            id,
            target,
            allow: allow.clone(),
            failure,
        });
        let name = target.display_name();
        self.emit(Change::PermissionAsked {
            permission: Permission {
                id,
                call_id: None,
                question: None,
                guest: None,
                title: format!(
                    "Codex reached its usage limit. Switch to {name} in this folder and share chat context on your next prompt? No work will be replayed."
                ),
                options: vec![
                    PermissionOption {
                        id: STAY.into(),
                        kind: PermissionKind::RejectOnce,
                        name: "Stay on Codex".into(),
                    },
                    PermissionOption {
                        id: allow,
                        // Never a generic allow or auto-accept shortcut.
                        kind: PermissionKind::Other,
                        name: format!("Switch and share with {name}"),
                    },
                ],
            },
        });
        Ok(())
    }

    pub(in crate::session) fn dismiss_failover(&mut self) {
        if let Some(pending) = self.inbox.confirmation.take() {
            self.emit(Change::PermissionResolved { id: pending.id });
        }
    }

    pub(in crate::session) fn answer_failover(
        &mut self,
        id: PermissionId,
        option: &str,
    ) -> Option<Result<(), Rejection>> {
        let pending = self.inbox.confirmation.as_ref().filter(|p| p.id == id)?;
        if option != STAY && option != pending.allow {
            return Some(Err(Rejection::UnknownOption));
        }
        let pending = self.inbox.confirmation.take()?;
        self.emit(Change::PermissionResolved { id });
        if option == STAY {
            return Some(Ok(()));
        }
        Some(self.accept_failover(pending))
    }

    fn accept_failover(&mut self, pending: Confirmation) -> Result<(), Rejection> {
        self.check_failover(&OneSwitch, pending.failure, pending.target)?;
        self.set_agent(pending.target)?;
        self.notice(
            NoticeLevel::Info,
            format!(
                "Review progress before continuing. Nothing was replayed. Your next prompt shares chat context with {}.",
                pending.target.display_name()
            ),
        );
        Ok(())
    }
}
