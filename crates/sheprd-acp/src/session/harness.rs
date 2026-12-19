//! Switching a chat to another built-in agent while its agent is idle.
//!
//! The session drops what the old agent told it (its session, modes,
//! settings, and sub-agents) but keeps the conversation, starts a new epoch
//! every client replaces its transcript with, and asks the program to start
//! the new agent ([`super::Flow::Launch`]). Once a prompt has reached an
//! agent, the one taking over gets the conversation with the user's next
//! prompt ([`super::thread`]). A switch waits for a running turn to end.
//!
//! An agent that exited starts again the same way when the person prompts
//! the chat, continuing its own session.

use sheprd_chat_protocol::{
    Agent, Change, Cursor, Entry, EntryId, EntryKind, Harnesses, NoticeLevel, OptionCategory,
    OptionKind, OptionValue, Rejection, ServerMessage, Setting, Settings, Status, Transcript,
};

use super::{HarnessId, Session, Update};

/// An agent switch requested while a turn is running, executed once that
/// turn finishes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PendingSwitch {
    pub(super) agent: Agent,
    pub(super) model: Option<String>,
}

/// The history a `session/load` replays: entries after `after`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Replay {
    after: Option<EntryId>,
}

impl Replay {
    pub(super) fn after(transcript: &Transcript) -> Self {
        Self {
            after: transcript.last_entry_id(),
        }
    }

    /// Whether `entry` came from the replay: its notices are the chat's own.
    fn holds(self, entry: &Entry) -> bool {
        self.after.is_none_or(|after| entry.id > after)
            && !matches!(entry.kind, EntryKind::Notice { .. })
    }
}
use crate::rpc;

impl<R: FnMut(Update)> Session<R> {
    /// Whether the chat is still waiting for its initial `--load`/`--resume`
    /// session to finish replaying its history.
    fn loading_initial(&self) -> bool {
        !self.ready
            && self.transcript.status == Status::Starting
            && self.config.load.is_some()
            && !self.thread.replaying()
    }

    pub(super) fn set_agent(&mut self, agent: Agent) -> Result<(), Rejection> {
        self.switch_agent(agent, None, false)
    }

    pub(super) fn switch_agent(
        &mut self,
        agent: Agent,
        model: Option<String>,
        when_idle: bool,
    ) -> Result<(), Rejection> {
        let model = model.and_then(|model| {
            let trimmed = model.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        });
        let harnesses = self
            .transcript
            .harnesses
            .as_ref()
            .ok_or(Rejection::AgentFixed)?;
        // While an initial loaded session is still replaying history, wait
        // before switching so the conversation is not lost.
        if self.loading_initial() {
            return Err(Rejection::AgentFixed);
        }
        if !harnesses.available.contains(&agent) {
            return Err(Rejection::AgentMissing);
        }
        if harnesses.current == Some(agent) {
            if let Some(pending) = self.pending_switch.take() {
                let notice = self.projector.notice(
                    NoticeLevel::Info,
                    format!(
                        "Cancelled scheduled switch to {}.",
                        pending.agent.display_name()
                    ),
                );
                self.emit(notice);
            }
            if let Some(requested) = model {
                return self.select_model_now(requested);
            }
            return Ok(());
        }
        if self.turn.is_some() {
            if !when_idle {
                return Err(Rejection::AgentFixed);
            }
            let message = match &model {
                Some(model) => format!(
                    "Will switch to {} ({model}) when this turn finishes.",
                    agent.display_name()
                ),
                None => format!(
                    "Will switch to {} when this turn finishes.",
                    agent.display_name()
                ),
            };
            self.pending_switch = Some(PendingSwitch { agent, model });
            let notice = self.projector.notice(NoticeLevel::Info, message);
            self.emit(notice);
            return Ok(());
        }
        let available = harnesses.available.clone();
        self.switch_with_model(agent, available, model);
        Ok(())
    }

    /// Selects `requested` on the current agent's model setting, or queues it
    /// for `session_opened` when the agent is still starting without known
    /// options yet.
    fn select_model_now(&mut self, requested: String) -> Result<(), Rejection> {
        if let Some((option_id, choice_id)) = self
            .transcript
            .option(OptionCategory::Model)
            .and_then(|option| {
                option
                    .find_choice(&requested)
                    .map(|choice| (option.id.clone(), choice.id.clone()))
            })
        {
            return self.set_option(option_id, &OptionValue::Choice { id: choice_id });
        }
        if !self.ready
            && self.transcript.status == Status::Starting
            && self.transcript.option(OptionCategory::Model).is_none()
        {
            self.pending_model = Some(requested);
            return Ok(());
        }
        Err(Rejection::UnknownSetting)
    }

    /// Switches to `agent` and schedules `model` to be selected once `agent`'s
    /// session opens.
    pub(super) fn switch_with_model(
        &mut self,
        agent: Agent,
        available: Vec<Agent>,
        model: Option<String>,
    ) {
        self.switch(agent, available, false);
        let Some(requested) = model else {
            return;
        };
        // If known options already include the requested model, show it right
        // away while the new agent starts; `session_opened` still applies it
        // authoritatively against the live session.
        let mut options = self.transcript.options.clone();
        if let Some(option) = options
            .iter_mut()
            .find(|option| option.category == OptionCategory::Model)
            && let Some(choice_id) = option
                .find_choice(&requested)
                .map(|choice| choice.id.clone())
            && let OptionKind::Select { current, .. } = &mut option.kind
        {
            *current = choice_id;
            if options != self.transcript.options {
                self.emit(Change::Options { options });
            }
        }
        self.pending_model = Some(requested);
    }

    /// Applies any model requested alongside an agent switch once the new
    /// session has reported its live options.
    pub(super) fn apply_pending_model(&mut self) {
        let Some(requested) = self.pending_model.take() else {
            return;
        };
        let Some(agent) = self.config.harness else {
            return;
        };
        let Some((option_id, choice_id)) =
            self.transcript
                .option(OptionCategory::Model)
                .and_then(|option| {
                    option
                        .find_choice(&requested)
                        .map(|choice| (option.id.clone(), choice.id.clone()))
                })
        else {
            let notice = self.projector.notice(
                NoticeLevel::Warning,
                format!(
                    "Could not select model `{requested}`: not offered by {}.",
                    self.config.agent
                ),
            );
            self.emit(notice);
            return;
        };
        let carried = self.config.settings.get_or_insert_with(|| Settings {
            agent: agent.name().to_owned(),
            ..Settings::default()
        });
        carried.options.retain(|setting| setting.id != option_id);
        carried.options.insert(
            0,
            Setting {
                id: option_id,
                value: OptionValue::Choice { id: choice_id },
            },
        );
    }

    /// Runs a switch scheduled during a turn once that turn ends normally.
    pub(super) fn run_pending_switch(&mut self, cancelled: bool) -> bool {
        let Some(pending) = self.pending_switch.take() else {
            return false;
        };
        if cancelled {
            return false;
        }
        let Some(available) = self
            .transcript
            .harnesses
            .as_ref()
            .filter(|harnesses| {
                harnesses.available.contains(&pending.agent)
                    && harnesses.current != Some(pending.agent)
            })
            .map(|harnesses| harnesses.available.clone())
        else {
            return false;
        };
        self.switch_with_model(pending.agent, available, pending.model);
        true
    }

    /// Whether a prompt can start the chat's built-in agent again once it
    /// has exited. A headless chat ends with its agent instead, and a
    /// custom command is not one the chat can start.
    pub(super) fn restarts(&self) -> bool {
        !self.config.exit_with_agent
            && !self.transcript.read_only
            && self.transcript.harnesses.as_ref().is_some_and(|harnesses| {
                harnesses.current.is_some() && harnesses.current == self.config.harness
            })
    }

    /// Starts the agent that exited again, continuing its session, so the
    /// prompt that asked for it waits until it is ready.
    pub(super) fn restart(&mut self) {
        let Some(harnesses) = self.transcript.harnesses.as_ref() else {
            return;
        };
        let Some(agent) = harnesses.current else {
            return;
        };
        let available = harnesses.available.clone();
        self.switch(agent, available, true);
    }

    /// Starts an agent that failed or exited again, as the person asked.
    pub(super) fn restart_stopped(&mut self) -> Result<(), Rejection> {
        if !matches!(
            self.transcript.status,
            Status::Failed { .. } | Status::Exited { .. }
        ) {
            return Err(Rejection::NotReady);
        }
        if !self.restarts() {
            return Err(Rejection::Unsupported);
        }
        self.restart();
        Ok(())
    }

    pub(super) fn switch_after_auth(&mut self, agent: Agent) {
        self.switch(agent, vec![agent], true);
    }

    pub(super) fn replace_snapshot(&mut self) {
        // A new epoch: no client's cursor or logged change applies to the
        // new transcript, so every client replaces what it holds.
        let cursor = Cursor::new_epoch();
        self.epoch = cursor.epoch;
        self.seq = cursor.seq;
        self.entry_seqs.clear();
        self.log.clear();
        self.log_bytes = 0;
        let snapshot = ServerMessage::Snapshot {
            cursor,
            transcript: Box::new(self.transcript.clone()),
        };
        let before = self.remote_clients();
        self.subscribers
            .retain(|subscriber| subscriber.outbox.try_send(snapshot.clone()).is_ok());
        if self.remote_clients() != before {
            self.emit(Change::Clients {
                count: self.remote_clients(),
            });
        }
    }

    /// Hands the conversation to `agent`; `restart` when it is the one
    /// that held it, started again after it exited.
    fn switch(&mut self, agent: Agent, available: Vec<Agent>, restart: bool) {
        if !restart || self.idle.waking.is_none() {
            self.idle.switched();
        }
        self.pending_switch = None;
        self.pending_model = None;
        let leaving = self
            .config
            .harness
            .zip(self.acp_session.as_ref().map(|id| id.0.to_string()));
        self.keep_leaving();
        if !restart {
            self.thread.leaving(self.config.harness);
        }
        // An agent that exited before the conversation reached it is
        // started again as it was: with the session it was asked to
        // continue, if any, and as strictly.
        let replay = self.loading.take();
        if !restart || (self.thread.started() && self.idle.waking.is_none()) {
            self.keep_switched(agent);
            let resume = self
                .thread
                .switch(leaving, self.transcript.last_entry_id(), agent);
            self.config.load = resume;
            // A switch never fails for want of the earlier session: the
            // agent then starts a new one and gets the whole conversation.
            self.config.require_load = false;
        } else if let Some(replay) = replay {
            // The session it was loading replays again from the start.
            self.transcript.entries.retain(|entry| !replay.holds(entry));
        }
        // Nothing the old agent opened or asked carries over; its answers
        // still on their way are told apart by the new id.
        self.harness = HarnessId(self.harness.0 + 1);
        self.accepts = crate::files::Accepts::default();
        self.acp_session = None;
        self.asked.clear();
        self.auth_attempted = false;
        self.auth_methods.clear();
        if let Some(mut runner) = self.auth_runner.take() {
            runner.stop();
        }
        self.set_auth_prompt(None);
        self.can_load_session = false;
        self.can_steer = false;
        self.hook_steer.reset(false);
        // Prompts sent to the old agent go to the new one afresh, with the
        // conversation it is handed.
        self.steering.clear();
        self.legacy_model_option = false;
        self.cancel_sign_in();
        self.pending.clear();
        self.pictures = super::pictures::Pictures::default();
        self.ready = false;
        self.recovery.clear();
        self.turn = None;
        self.watchdog.clear();
        // The agent started again keeps its name and launch settings.
        if !restart {
            self.config.agent = agent.display_name().to_owned();
            self.context.switched(&self.config.agent);
            self.context.set_direct(agent == Agent::Antigravity);
            self.config.harness = Some(agent);
            self.config.login_hint = Some(agent.login_hint().to_owned());
        }

        let mut transcript = Transcript::new(self.config.agent.clone());
        // Guarded delivery belongs to the chat program, not the agent process.
        transcript.prompt_delivery_v1 = self.transcript.prompt_delivery_v1;
        self.inbox = super::inbox::Local::default();
        transcript.inbox = Some(
            self.transcript
                .inbox
                .unwrap_or_default()
                .reset(uuid::Uuid::new_v4(), 0),
        );
        transcript.auto_accept = self.transcript.auto_accept;
        transcript.clients = self.transcript.clients;
        // What the person is typing stays in their composers.
        transcript.draft = self.transcript.draft.take();
        // The conversation stays; what the old agent alone held does not.
        transcript.creator = self.transcript.creator.take();
        transcript.briefs = std::mem::take(&mut self.transcript.briefs);
        transcript.entries = std::mem::take(&mut self.transcript.entries);
        transcript.truncated = self.transcript.truncated;
        transcript.thread = self.transcript.thread.take();
        // What the conversation worked on stays listed, added by hand too.
        transcript.pull_requests = std::mem::take(&mut self.transcript.pull_requests);
        // Worktree-scoped panels belong to the checkout, not the agent process.
        transcript.worktree_rail_panels = self
            .worktree_rail
            .reload()
            .unwrap_or_else(|| std::mem::take(&mut self.transcript.worktree_rail_panels));
        // Prompts typed while the old agent started go to the new one.
        transcript.queued = std::mem::take(&mut self.transcript.queued);
        for queued in &mut transcript.queued {
            queued.steered = false;
        }
        // Guest prompts still wait for the person, who answers them on the
        // new transcript.
        transcript.permissions = self
            .transcript
            .permissions
            .iter()
            .filter(|permission| self.guests.waits(permission.id))
            .cloned()
            .collect();
        transcript.harnesses = Some(Harnesses {
            available,
            current: Some(agent),
        });
        super::known::seed(&self.config.known, Some(agent), &mut transcript);
        self.transcript = transcript;
        self.projector = self.projector.restart();
        // Settings carried into the chat were for the agent it started with.
        if !restart {
            self.config.settings = None;
        }

        self.replace_snapshot();
        self.thread_changed();
        if restart {
            let notice = self.projector.notice(
                NoticeLevel::Info,
                format!("Starting {} again.", self.config.agent),
            );
            self.emit(notice);
        } else if self.thread.started() {
            let notice = self.projector.notice(
                NoticeLevel::Info,
                format!("Switched to {}.", agent.display_name()),
            );
            self.emit(notice);
        }
        self.recall_picks();
        // The agent did not change: what records it, and its launch
        // arguments, stay.
        if !restart {
            (self.report)(Update::Harness(agent));
        }
        self.report_standing();
        self.launch = Some(agent);
    }

    /// The agent [`super::Flow::Launch`] asked for started: open the ACP
    /// connection to it.
    /// `given` is how it gets the chat's MCP servers.
    pub(crate) fn launched(&mut self, outbox: rpc::Outbox, pid: u32, given: crate::mcp::Given) {
        self.config.given = given;
        (self.report)(Update::Started(pid));
        self.outbox = outbox;
        self.start();
    }

    /// The agent [`super::Flow::Launch`] asked for could not start. The
    /// choice stays open, so another agent can still be picked.
    pub(crate) fn launch_failed(&mut self, error: &crate::Error) {
        let mut message = error.to_string();
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            message.push_str(": ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        self.fail(&message);
    }
}
