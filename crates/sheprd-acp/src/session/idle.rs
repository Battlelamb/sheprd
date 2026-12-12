//! Keep the pane, transcript and attach socket alive when a native agent
//! has a durable session and no work left. Only the agent needs restarting.

use std::time::{Duration, Instant};

use sheprd_chat_protocol::{Agent, Settings, Status, TurnEnd};

use super::{HarnessId, Session, Update};

const TRIM_AFTER: Duration = Duration::from_secs(5 * 60);
const DEFAULT_MINUTES: u64 = 30;

#[derive(Default)]
pub(super) struct Idle {
    enabled: bool,
    trim: Option<Instant>,
    sleep: Option<Instant>,
    interval: Option<Duration>,
    // A completed turn on this particular harness, not history from another.
    completed: bool,
    asleep: bool,
    pub(super) waking: Option<Settings>,
    // Never open a second writer on a session still owned by the retiring agent.
    pub(super) retiring: Option<HarnessId>,
}

impl Idle {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.trim.into_iter().chain(self.sleep).min()
    }

    pub(super) fn used(&mut self, now: Instant) {
        if !self.enabled {
            return;
        }
        self.trim = Some(now + TRIM_AFTER);
        self.sleep = self.interval.and_then(|after| now.checked_add(after));
    }

    pub(super) fn finished(&mut self, end: TurnEnd) {
        self.completed = end == TurnEnd::Done;
    }

    pub(super) fn switched(&mut self) {
        self.completed = false;
        self.asleep = false;
        self.waking = None;
    }
}

impl<R: FnMut(Update)> Session<R> {
    pub(crate) fn enable_idle(&mut self) {
        let minutes = std::env::var("SHEPRD_CHAT_HIBERNATE_MINUTES")
            .map_or(DEFAULT_MINUTES, |s| s.parse().unwrap_or(0));
        self.configure_idle(if cfg!(target_os = "linux") {
            minutes
        } else {
            0
        });
    }

    pub(super) fn configure_idle(&mut self, minutes: u64) {
        self.idle.enabled = true;
        self.idle.interval = minutes
            .checked_mul(60)
            .filter(|s| *s > 0)
            .map(Duration::from_secs);
        self.idle.used(Instant::now());
    }

    fn quiet(&self) -> bool {
        self.transcript.status == Status::Idle
            && self.turn.is_none()
            && self.transcript.turn.is_none()
            && self.transcript.still_running() == 0
            && self.asked.is_empty()
            && self.transcript.permissions.is_empty()
            && self.transcript.queued.is_empty()
            && self.pending.is_empty()
            && self.steering.is_empty()
            && self.pending_switch.is_none()
            && self.auth_runner.is_none()
            && self.transcript.auth.is_none()
            && !self.carrying()
    }

    /// Returns true only when the caller should retire its current child.
    pub(crate) fn idle_at(
        &mut self,
        now: Instant,
        saved_and_quiet: impl FnOnce(Agent, &str) -> bool,
    ) -> bool {
        if self.idle.deadline().is_none_or(|at| now < at) {
            return false;
        }
        if !self.quiet() {
            self.idle.used(now);
            return false;
        }
        // Reconnecting clients can always obtain a snapshot or delta. Keep
        // entry sequence numbers, media locations and command deduplication.
        self.log = Default::default();
        self.log_bytes = 0;
        self.media.release_cached_images(
            &self.transcript,
            self.keep.as_ref().is_some_and(super::keep::Keep::kept),
        );
        self.idle.trim = None;
        if self.idle.sleep.is_none_or(|at| now < at) {
            return false;
        }
        self.idle.sleep = self.idle.interval.and_then(|after| now.checked_add(after));
        let (Some(agent @ (Agent::Codex | Agent::Claude)), Some(session)) =
            (self.config.harness, self.acp_session.as_ref())
        else {
            return false;
        };
        if !self.ready
            || !self.restarts()
            || !self.can_load_session
            || !self.idle.completed
            || self.temporary.deadline().is_some()
            || !matches!(self.config.given, crate::mcp::Given::Launched { .. })
            || self
                .transcript
                .draft
                .as_ref()
                .is_some_and(|d| !d.text.trim().is_empty())
            || !sheprd_chat_protocol::restore::session_id_is_plain(&session.0)
            || !saved_and_quiet(agent, &session.0)
        {
            return false;
        }
        self.config.load = Some(session.0.to_string());
        self.config.require_load = true;
        self.save_history(true);
        self.keep_entries();
        self.idle.retiring = Some(self.harness);
        self.harness = HarnessId(self.harness.0 + 1);
        self.idle.sleep = None;
        self.idle.asleep = true;
        self.idle.completed = false;
        self.ready = false;
        true
    }

    /// Reading a sleeping chat is free. Prompts and agent settings start
    /// the handshake, then follow the normal startup queue and deferred picks.
    pub(super) fn wake(&mut self) {
        if !self.idle.asleep {
            return;
        }
        let Some(agent) = self.config.harness else {
            return;
        };
        self.idle.asleep = false;
        // Auto-accept remains in the live transcript and may change even
        // during launch. Do not restore an old value over a newer choice.
        let mut settings = Settings::of(agent, &self.transcript);
        settings.auto_accept = false;
        self.idle.waking = Some(settings);
        self.auth_attempted = false;
        self.auth_methods.clear();
        self.can_load_session = false;
        self.hook_steer.reset(false);
        self.status(Status::Starting);
        self.launch = Some(agent);
    }
}
