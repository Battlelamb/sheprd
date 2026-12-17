//! App-wide automatic and on-demand updater for installed local coding agent
//! CLIs (Claude, Codex, Antigravity, OpenCode, Pi, Copilot, Gemini, Kimi, Muse).
//!
//! Runs at most one local update job at a time on GPUI's background executor:
//! - Automatic background passes run after a short startup delay and then
//!   every 4 hours while `[updates] auto_update_clis` is enabled. Immediately
//!   before updating each individual CLI, the service rechecks current local
//!   session activity across open windows and defers any busy agent.
//! - Background passes use [`UpdateMode::Background`], skipping script-running
//!   package managers (Homebrew, Volta) until the user triggers a manual update.
//! - Manual passes (Settings > Chat > Agents or `sheprd update clis run` from a
//!   user shell) acknowledge synchronously on the UI thread before spawning work.
//! - Whenever one or more CLIs advance to a new version, the main window
//!   re-probes `sheprd-acp agents --json` and shows a brief success notice.
// i18n: migrated

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, Context, EntityId, Global};
use sheprd_chat_protocol::Agent;
use sheprd_client::{
    agent_manage::{
        self,
        update::{
            SkipReason, UpdateMode, UpdateOutcome, installed_local_agents,
            update_agent_local_with_mode,
        },
    },
    protocol::AgentStatus,
};

use crate::{SheprdWindow, i18n::fl, window::Flash};

/// Wait after app launch before running the first automatic CLI update pass so
/// startup stays responsive and does not contend with initial probes.
const STARTUP_DELAY: Duration = Duration::from_secs(30);

/// How often automatic background CLI update passes run.
const AUTO_CHECK_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

/// How long a window's reported busy-agent set stays active before pruning.
const BUSY_REPORT_TTL: Duration = Duration::from_secs(5);

/// Current update stage for one local agent CLI.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum CliUpdateStage {
    #[default]
    Idle,
    Updating {
        step: String,
    },
    Updated {
        previous: Option<String>,
        current: Option<String>,
        method: String,
    },
    UpToDate {
        version: Option<String>,
        method: String,
    },
    Skipped {
        reason: String,
    },
    Failed {
        message: String,
    },
}

impl CliUpdateStage {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Updating { .. } => "updating",
            Self::Updated { .. } => "updated",
            Self::UpToDate { .. } => "up_to_date",
            Self::Skipped { .. } => "skipped",
            Self::Failed { .. } => "failed",
        }
    }
}

/// Recorded update state for one agent CLI.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct CliUpdateEntry {
    pub stage: CliUpdateStage,
    pub checked_at: Option<Instant>,
}

/// A CLI that just advanced to a newer version, pending a window notice and
/// local agent inventory refresh.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UpdatedCliNotice {
    pub agent: Agent,
    pub version: Option<String>,
}

/// Read-only snapshot of the CLI updater state for UI and CLI reporting.
#[derive(Clone, Debug)]
pub(crate) struct CliUpdateSnapshot {
    pub installed: bool,
    pub auto_update: bool,
    pub running: bool,
    pub last_check_secs_ago: Option<u64>,
    pub entries: Vec<(Agent, CliUpdateEntry)>,
}

type RunnerFn = Arc<dyn Fn(Agent, UpdateMode) -> agent_manage::Result<UpdateOutcome> + Send + Sync>;
type DiscoverFn = Arc<dyn Fn() -> Vec<Agent> + Send + Sync>;

/// App-wide coordinator for local coding agent CLI updates.
pub(crate) struct CliUpdater {
    auto_update: bool,
    installed_at: Instant,
    last_auto_check: Option<Instant>,
    last_check: Option<Instant>,
    running: bool,
    revision: u64,
    last_polled_revision: u64,
    entries: HashMap<Agent, CliUpdateEntry>,
    busy_by_window: HashMap<EntityId, (HashSet<Agent>, Instant)>,
    pending_notices: Vec<UpdatedCliNotice>,
    runner: RunnerFn,
    discover: DiscoverFn,
}

impl Global for CliUpdater {}

impl CliUpdater {
    fn new(auto_update: bool, now: Instant) -> Self {
        Self {
            auto_update,
            installed_at: now,
            last_auto_check: None,
            last_check: None,
            running: false,
            revision: 0,
            last_polled_revision: 0,
            entries: HashMap::new(),
            busy_by_window: HashMap::new(),
            pending_notices: Vec::new(),
            runner: Arc::new(|agent, mode| update_agent_local_with_mode(agent, mode, |_| {})),
            discover: Arc::new(installed_local_agents),
        }
    }

    /// Installs the global CLI updater service for normal, primary, non-demo runs.
    pub(crate) fn install(cx: &mut App) {
        let auto_update = cx
            .try_global::<crate::app::InitialAppearance>()
            .map(|appearance| appearance.config.updates.auto_update_clis)
            .unwrap_or(true);
        cx.set_global(Self::new(auto_update, Instant::now()));
    }

    pub(crate) fn revision(cx: &App) -> u64 {
        cx.try_global::<Self>()
            .map_or(0, |service| service.revision)
    }

    pub(crate) fn is_running(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|service| service.running)
    }

    pub(crate) fn entry(agent: Agent, cx: &App) -> Option<CliUpdateEntry> {
        cx.try_global::<Self>()
            .and_then(|service| service.entries.get(&agent).cloned())
    }

    pub(crate) fn snapshot(cx: &App) -> CliUpdateSnapshot {
        let Some(service) = cx.try_global::<Self>() else {
            return CliUpdateSnapshot {
                installed: false,
                auto_update: false,
                running: false,
                last_check_secs_ago: None,
                entries: Vec::new(),
            };
        };
        let now = Instant::now();
        let entries = Agent::ALL
            .iter()
            .copied()
            .filter_map(|agent| {
                service
                    .entries
                    .get(&agent)
                    .cloned()
                    .map(|entry| (agent, entry))
            })
            .collect();
        CliUpdateSnapshot {
            installed: true,
            auto_update: service.auto_update,
            running: service.running,
            last_check_secs_ago: service
                .last_check
                .map(|at| now.saturating_duration_since(at).as_secs()),
            entries,
        }
    }

    fn record_busy(&mut self, window_id: EntityId, busy: HashSet<Agent>, now: Instant) {
        self.busy_by_window.insert(window_id, (busy, now));
        self.busy_by_window
            .retain(|_, (_, seen)| now.saturating_duration_since(*seen) < BUSY_REPORT_TTL);
    }

    fn is_agent_busy(&mut self, agent: Agent, now: Instant) -> bool {
        self.busy_by_window
            .retain(|_, (_, seen)| now.saturating_duration_since(*seen) < BUSY_REPORT_TTL);
        self.busy_by_window
            .values()
            .any(|(busy, _)| busy.contains(&agent))
    }

    fn is_auto_due(&self, now: Instant) -> bool {
        if !self.auto_update || self.running {
            return false;
        }
        match self.last_auto_check {
            None => now.saturating_duration_since(self.installed_at) >= STARTUP_DELAY,
            Some(last) => now.saturating_duration_since(last) >= AUTO_CHECK_INTERVAL,
        }
    }

    /// Triggers an immediate manual update pass for all installed local agent CLIs.
    /// Returns `false` if the service is unavailable or a pass is already running.
    pub(crate) fn check_now(cx: &mut App) -> bool {
        Self::start_batch(None, UpdateMode::Manual, cx)
    }

    /// Triggers an immediate manual update for a single local agent CLI.
    /// Marks the agent as `Updating` synchronously before spawning work.
    pub(crate) fn update_agent(agent: Agent, cx: &mut App) -> bool {
        Self::start_batch(Some(vec![agent]), UpdateMode::Manual, cx)
    }

    fn start_batch(explicit: Option<Vec<Agent>>, mode: UpdateMode, cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        let is_auto = mode == UpdateMode::Background;
        let Some((runner, discover)) = ({
            let service = cx.global_mut::<Self>();
            if service.running {
                None
            } else {
                service.running = true;
                if is_auto {
                    service.last_auto_check = Some(Instant::now());
                }
                if let Some(ref agents) = explicit {
                    let label = fl!("settings-chat-agent-updating");
                    for &agent in agents {
                        service.entries.insert(
                            agent,
                            CliUpdateEntry {
                                stage: CliUpdateStage::Updating {
                                    step: label.clone(),
                                },
                                checked_at: service.entries.get(&agent).and_then(|e| e.checked_at),
                            },
                        );
                    }
                }
                service.revision = service.revision.wrapping_add(1);
                Some((Arc::clone(&service.runner), Arc::clone(&service.discover)))
            }
        }) else {
            return false;
        };
        cx.refresh_windows();

        let updating_label = fl!("settings-chat-agent-updating");
        cx.spawn(async move |cx| {
            let targets: Vec<Agent> = match explicit {
                Some(agents) => agents,
                None => {
                    cx.background_executor()
                        .spawn(async move { discover() })
                        .await
                }
            };

            for agent in targets {
                // Recheck the setting and live session activity immediately
                // before each automatic update so disabling `auto_update_clis`
                // stops remaining queued updates and any agent that started
                // working during an earlier CLI's update is deferred.
                if is_auto {
                    let (still_enabled, busy_now) = cx.update_global::<Self, _>(|service, _| {
                        (
                            service.auto_update,
                            service.is_agent_busy(agent, Instant::now()),
                        )
                    });
                    if !still_enabled {
                        tracing::debug!(
                            category = "cli_updater",
                            agent = agent.name(),
                            "Stopping background CLI update pass after auto_update_clis was disabled"
                        );
                        break;
                    }
                    if busy_now {
                        tracing::debug!(
                            category = "cli_updater",
                            agent = agent.name(),
                            "Deferring background CLI update while agent session is busy"
                        );
                        continue;
                    }
                }

                let step = updating_label.clone();
                cx.update_global::<Self, _>(|service, cx| {
                    let checked_at = service.entries.get(&agent).and_then(|e| e.checked_at);
                    service.entries.insert(
                        agent,
                        CliUpdateEntry {
                            stage: CliUpdateStage::Updating { step },
                            checked_at,
                        },
                    );
                    service.revision = service.revision.wrapping_add(1);
                    cx.refresh_windows();
                });

                let run = Arc::clone(&runner);
                let result = cx
                    .background_executor()
                    .spawn(async move { run(agent, mode) })
                    .await;

                cx.update_global::<Self, _>(|service, cx| {
                    service.record_result(agent, result, is_auto, Instant::now());
                    cx.refresh_windows();
                });
            }

            cx.update_global::<Self, _>(|service, cx| {
                service.running = false;
                service.last_check = Some(Instant::now());
                service.revision = service.revision.wrapping_add(1);
                cx.refresh_windows();
            });
        })
        .detach();
        true
    }

    fn record_result(
        &mut self,
        agent: Agent,
        result: agent_manage::Result<UpdateOutcome>,
        is_auto: bool,
        now: Instant,
    ) {
        let stage = match result {
            Ok(UpdateOutcome::Updated {
                previous,
                current,
                method,
                ..
            }) => {
                tracing::info!(
                    category = "cli_updater",
                    agent = agent.name(),
                    method = method.label(),
                    previous = previous.as_deref().unwrap_or("unknown"),
                    current = current.as_deref().unwrap_or("unknown"),
                    "Updated coding agent CLI"
                );
                self.pending_notices.push(UpdatedCliNotice {
                    agent,
                    version: current.clone(),
                });
                CliUpdateStage::Updated {
                    previous,
                    current,
                    method: method.label().to_owned(),
                }
            }
            Ok(UpdateOutcome::UpToDate {
                version, method, ..
            }) => {
                tracing::debug!(
                    category = "cli_updater",
                    agent = agent.name(),
                    method = method.label(),
                    version = version.as_deref().unwrap_or("unknown"),
                    "Coding agent CLI is up to date"
                );
                CliUpdateStage::UpToDate {
                    version,
                    method: method.label().to_owned(),
                }
            }
            Ok(UpdateOutcome::Skipped { reason, .. }) => {
                let text = skip_reason_text(&reason);
                tracing::debug!(
                    category = "cli_updater",
                    agent = agent.name(),
                    reason = text.as_str(),
                    "Skipped coding agent CLI update"
                );
                CliUpdateStage::Skipped { reason: text }
            }
            Err(error) => {
                let message = error.to_string();
                if is_auto {
                    tracing::warn!(
                        category = "cli_updater",
                        agent = agent.name(),
                        error = %message,
                        "Background coding agent CLI update failed"
                    );
                } else {
                    tracing::warn!(
                        category = "cli_updater",
                        agent = agent.name(),
                        error = %message,
                        "Coding agent CLI update failed"
                    );
                }
                CliUpdateStage::Failed { message }
            }
        };

        self.entries.insert(
            agent,
            CliUpdateEntry {
                stage,
                checked_at: Some(now),
            },
        );
        self.revision = self.revision.wrapping_add(1);
    }

    fn poll_from_window(
        window_id: EntityId,
        enabled: bool,
        busy: HashSet<Agent>,
        now: Instant,
        cx: &mut App,
    ) -> (bool, Vec<UpdatedCliNotice>) {
        if !cx.has_global::<Self>() {
            return (false, Vec::new());
        }
        let should_start = {
            let service = cx.global_mut::<Self>();
            service.record_busy(window_id, busy, now);
            if service.auto_update != enabled {
                service.auto_update = enabled;
                service.revision = service.revision.wrapping_add(1);
            }
            service.is_auto_due(now)
        };
        if should_start {
            let _ = Self::start_batch(None, UpdateMode::Background, cx);
        }
        let service = cx.global_mut::<Self>();
        let changed = service.revision != service.last_polled_revision;
        service.last_polled_revision = service.revision;
        let notices = std::mem::take(&mut service.pending_notices);
        (changed, notices)
    }
}

fn skip_reason_text(reason: &SkipReason) -> String {
    match reason {
        SkipReason::ManualOnly { method } => {
            fl!("settings-chat-agent-update-manual-only", method = *method)
        }
        SkipReason::NotInstalled => fl!("settings-chat-agent-update-not-installed"),
        SkipReason::PinnedInMise { tool, version } => fl!(
            "settings-chat-agent-update-pinned",
            tool = tool.as_str(),
            version = version.as_str()
        ),
        SkipReason::UnresolvedMise => fl!("settings-chat-agent-update-unresolved-mise"),
        SkipReason::Unsupported => fl!("settings-chat-agent-update-unsupported"),
    }
}

/// Maps a Herdr agent name or display label to a built-in [`Agent`].
pub(crate) fn agent_from_identity(identity: &str) -> Option<Agent> {
    let lower = identity.trim().to_ascii_lowercase();
    if let Ok(agent) = lower.parse::<Agent>() {
        return Some(agent);
    }
    if let Some(&agent) = Agent::ALL
        .iter()
        .find(|agent| agent.display_name().eq_ignore_ascii_case(&lower))
    {
        return Some(agent);
    }
    match lower.as_str() {
        "agy" | "antigravity_cli" | "antigravity-cli" => Some(Agent::Antigravity),
        // i18n: data
        "claude-code" | "claude_code" | "claude code" => Some(Agent::Claude),
        "codex-cli" | "codex_cli" => Some(Agent::Codex),
        "gemini-cli" | "gemini_cli" => Some(Agent::Gemini),
        "kimi-cli" | "kimi_cli" => Some(Agent::Kimi),
        _ => None,
    }
}

/// Resolves a built-in [`Agent`] from a Herdr snapshot's `agent` and
/// `display_agent` fields, falling back to `display_agent` when `agent` is a
/// generic wrapper such as `"acp"`.
pub(crate) fn resolve_busy_agent(
    agent: Option<&str>,
    display_agent: Option<&str>,
) -> Option<Agent> {
    agent
        .and_then(agent_from_identity)
        .or_else(|| display_agent.and_then(agent_from_identity))
}

fn updated_notice_text(notices: &[UpdatedCliNotice]) -> Option<String> {
    match notices {
        [] => None,
        [single] => match single.version.as_deref() {
            Some(version) => Some(fl!(
                "window-notices-cli-updated-version",
                agent = single.agent.display_name(),
                version = version
            )),
            None => Some(fl!(
                "window-notices-cli-updated",
                agent = single.agent.display_name()
            )),
        },
        many => Some(fl!(
            "window-notices-clis-updated",
            count = many.len() as u64
        )),
    }
}

impl SheprdWindow {
    /// Polls the app-wide CLI auto-updater on window ticks, triggers periodic
    /// local passes when `[updates] auto_update_clis` is enabled, re-probes
    /// local agent inventory after updates, and flashes a brief success notice.
    pub(crate) fn poll_cli_updater(&mut self, cx: &mut Context<Self>) {
        let enabled = self.config.updates.auto_update_clis;
        let busy = self.busy_local_agents();
        let (changed, notices) =
            CliUpdater::poll_from_window(cx.entity_id(), enabled, busy, Instant::now(), cx);
        if !notices.is_empty() {
            if let Some(endpoint_id) = self
                .endpoints
                .iter()
                .find(|endpoint| !endpoint.connection.target.is_remote())
                .map(|endpoint| endpoint.id.clone())
            {
                self.probe_chat_agents_for(&endpoint_id, true, cx);
            }
            if let Some(message) = updated_notice_text(&notices) {
                self.show_flash(Flash::success(message), cx);
            }
        }
        if changed || !notices.is_empty() {
            cx.notify();
        }
    }

    /// Local built-in agents that currently have a busy or blocked session on
    /// this machine, so automatic background CLI updates defer them until idle.
    fn busy_local_agents(&self) -> HashSet<Agent> {
        let mut busy = HashSet::new();
        if !self.endpoints.is_empty()
            && !self.endpoints[0].connection.target.is_remote()
            && let Some(snapshot) = self.live_at(0).snapshot.as_ref()
        {
            for agent in &snapshot.agents {
                if matches!(
                    agent.agent_status,
                    AgentStatus::Working | AgentStatus::Blocked
                ) && let Some(parsed) =
                    resolve_busy_agent(agent.agent.as_deref(), agent.display_agent.as_deref())
                {
                    busy.insert(parsed);
                }
            }
        }
        if let Some(index) = self.core_host()
            && let Some(core) = self.sessions(index).core
        {
            for agent in &core.agents {
                if matches!(agent.status, AgentStatus::Working | AgentStatus::Blocked)
                    && let Some(identity) = agent.identity.as_deref()
                    && let Some(parsed) = agent_from_identity(identity)
                {
                    busy.insert(parsed);
                }
            }
        }
        busy
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
