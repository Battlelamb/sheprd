//! App-wide background automatic Git pull across open local repositories.
//!
//! One [`sheprd_vcs::git::AutoPull`] worker serves every window so multiple
//! windows never fetch or fast-forward the same repository concurrently. Each
//! window reports its own checkouts and busy state keyed by [`EntityId`], and
//! the service merges busy state across all live windows so one window's idle
//! report can never erase another window's busy check. Once no window has
//! `auto_pull` enabled for [`RELEASE`], the worker stops.
// i18n: migrated

use crate::{
    SheprdWindow,
    git::{AutoPull, AutoPullCheckout, Pulled},
    i18n::fl,
    pull_request::{Input, Origin, kept_input, workspace_input},
    window::Flash,
};
use gpui::{App, Context, EntityId, Global};
use sheprd_client::protocol::AgentStatus;
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};

/// How long a window's contribution and the shared worker outlive its last
/// tick, so staggered config reloads across windows never interrupt a pass and
/// closed windows drop their state automatically.
const RELEASE: Duration = Duration::from_secs(1);

struct WindowReport {
    enabled: bool,
    checkouts: Vec<AutoPullCheckout>,
    seen: Instant,
}

#[derive(Default)]
struct AutoPullService {
    worker: AutoPull,
    windows: HashMap<EntityId, WindowReport>,
    wanted: Option<Instant>,
}

impl Global for AutoPullService {}

impl AutoPullService {
    fn active(&self, now: Instant) -> bool {
        self.wanted
            .is_some_and(|at| now.saturating_duration_since(at) < RELEASE)
    }

    fn poll(
        &mut self,
        window_id: EntityId,
        enabled: bool,
        checkouts: Vec<AutoPullCheckout>,
        now: Instant,
    ) -> Vec<Pulled> {
        if enabled {
            self.wanted = Some(now);
            self.windows.insert(
                window_id,
                WindowReport {
                    enabled: true,
                    checkouts,
                    seen: now,
                },
            );
        } else if self.active(now) {
            // Keep reporting busy checkouts from this window while another
            // window still has `auto_pull` enabled during a staggered reload.
            let busy_only: Vec<AutoPullCheckout> =
                checkouts.into_iter().filter(|c| c.busy).collect();
            self.windows.insert(
                window_id,
                WindowReport {
                    enabled: false,
                    checkouts: busy_only,
                    seen: now,
                },
            );
        } else {
            self.windows.remove(&window_id);
        }

        self.windows
            .retain(|_, report| now.saturating_duration_since(report.seen) < RELEASE);

        let any_enabled = self.windows.values().any(|report| report.enabled);
        if any_enabled {
            self.wanted = Some(now);
        }
        if !self.active(now) {
            if self.wanted.is_some() || !self.windows.is_empty() {
                self.worker.reset();
                self.windows.clear();
                self.wanted = None;
            }
            return Vec::new();
        }

        if any_enabled {
            let combined = self.combined_checkouts();
            self.worker.sync(combined, now);
        }
        self.worker.poll(now)
    }

    fn combined_checkouts(&self) -> Vec<AutoPullCheckout> {
        let mut combined = Vec::new();
        for report in self.windows.values() {
            if report.enabled {
                combined.extend(report.checkouts.iter().cloned());
            } else {
                combined.extend(report.checkouts.iter().filter(|c| c.busy).cloned());
            }
        }
        combined
    }
}

/// Extract a short repository label from a Git common-dir or worktree key
/// (for example `"/Users/me/herdr-gpui/.git"` -> `"herdr-gpui"`).
fn repo_name(repo_key: &str) -> Option<&str> {
    let path = Path::new(repo_key);
    let name = match path.file_name().and_then(|s| s.to_str()) {
        Some(".git") => path.parent()?.file_name()?.to_str()?,
        Some(other) => other.strip_suffix(".git").unwrap_or(other),
        None => return None,
    };
    (!name.is_empty()).then_some(name)
}

/// Format a bounded comma-separated summary of items (at most `limit` shown,
/// with `+N` for the remainder).
fn summarize_list(items: &[&str], limit: usize) -> String {
    if items.len() <= limit {
        return items.join(", ");
    }
    let shown = items[..limit].join(", ");
    let rest = items.len() - limit;
    format!("{shown} +{rest}")
}

/// Build the success flash after one or more branches were fast-forwarded,
/// pairing the branch summary with repository/branch detail and a Git icon.
fn pulled_flash(pulled: &[Pulled]) -> Option<Flash> {
    let mut branches: Vec<&str> = Vec::new();
    let mut repos: Vec<&str> = Vec::new();
    for repo in pulled {
        if repo.branches.is_empty() {
            continue;
        }
        if let Some(name) = repo_name(&repo.repo_key)
            && !repos.contains(&name)
        {
            repos.push(name);
        }
        for branch in &repo.branches {
            branches.push(branch.as_str());
        }
    }
    let title = match branches.as_slice() {
        [] => return None,
        [branch] => fl!("window-notices-auto-pulled-branch", branch = *branch),
        many => fl!(
            "window-notices-auto-pulled-branches",
            count = many.len() as u64
        ),
    };
    let detail = match (branches.as_slice(), repos.as_slice()) {
        ([_], [repo]) => Some((*repo).to_owned()),
        ([_], []) => None,
        ([_, ..], [repo]) => Some(format!("{repo} · {}", summarize_list(&branches, 2))),
        ([_, ..], []) => Some(summarize_list(&branches, 3)),
        (_, many_repos) => Some(summarize_list(many_repos, 2)),
    };
    let mut flash = Flash::success(title).with_icon("icons/git-branch.svg");
    if let Some(detail) = detail {
        flash = flash.with_detail(detail);
    }
    Some(flash)
}

impl SheprdWindow {
    /// Synchronize open local repositories with the app-wide auto-pull worker
    /// when `auto_pull` is enabled, refreshing Git status and flashing a brief
    /// notice whenever branches advance.
    pub(crate) fn update_auto_pull(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let enabled = self.config.auto_pull;
        let checkouts = if enabled || service_active(now, cx) {
            self.auto_pull_checkouts()
        } else {
            Vec::new()
        };
        let window_id = cx.entity_id();
        let pulled = poll_service(window_id, enabled, checkouts, now, cx);
        if pulled.is_empty() {
            return;
        }
        self.git.expire_all(Instant::now());
        if let Some(flash) = pulled_flash(&pulled) {
            self.show_flash(flash, cx);
        }
        cx.notify();
    }

    /// Every local checkout open in this window (Herdr 1 workspaces, Herdr 2
    /// kept workspaces, and the focused local checkout), along with whether an
    /// agent or manual Git action is currently busy in each one.
    fn auto_pull_checkouts(&self) -> Vec<AutoPullCheckout> {
        let mut checkouts = Vec::new();
        let manual_busy = self.git.running().is_some();
        let tracked = self.git.tracked();

        if !self.endpoints.is_empty()
            && self.local_git_endpoint(0)
            && let Some(snapshot) = self.live_at(0).snapshot.as_ref()
        {
            let core_agents = self.sessions(0).core;
            for workspace in &snapshot.workspaces {
                let input = workspace_input(workspace, &Origin::Local).ok().or_else(|| {
                    // Detached HEAD workspaces still identify a repository
                    // whose other branches should be pulled.
                    let repo_key = workspace
                        .worktree
                        .as_ref()
                        .map(|tree| tree.key.clone())
                        .filter(|key| Path::new(key).is_absolute());
                    let checkout = (!workspace.new_workspace_cwd.is_empty()
                        && Path::new(&workspace.new_workspace_cwd).is_absolute())
                    .then(|| workspace.new_workspace_cwd.clone());
                    if repo_key.is_none() && checkout.is_none() {
                        return None;
                    }
                    Some(Input {
                        repo_key,
                        branch: String::new(),
                        checkout,
                    })
                });
                let Some(input) = input else {
                    continue;
                };
                let core_busy = core_agents.as_ref().is_some_and(|core| {
                    core.agents.iter().any(|agent| {
                        agent.workspace == workspace.workspace_id
                            && matches!(agent.status, AgentStatus::Working | AgentStatus::Blocked)
                    })
                });
                let busy = matches!(
                    workspace.agent_status,
                    AgentStatus::Working | AgentStatus::Blocked
                ) || core_busy
                    || (manual_busy && tracked == Some(&input));
                checkouts.push(AutoPullCheckout { input, busy });
            }
        }

        if let Some(index) = self.core_host()
            && let Some(core) = self.sessions(index).core
        {
            for workspace in &core.workspaces {
                let input = kept_input(workspace, false).or_else(|| {
                    let repo_key = workspace
                        .worktree
                        .as_ref()
                        .map(|tree| tree.key.clone())
                        .filter(|key| Path::new(key).is_absolute());
                    let checkout = (!workspace.cwd.is_empty()
                        && Path::new(&workspace.cwd).is_absolute())
                    .then(|| workspace.cwd.clone());
                    if repo_key.is_none() && checkout.is_none() {
                        return None;
                    }
                    Some(Input {
                        repo_key,
                        branch: String::new(),
                        checkout,
                    })
                });
                let Some(input) = input else {
                    continue;
                };
                let busy = matches!(
                    workspace.status,
                    AgentStatus::Working | AgentStatus::Blocked
                ) || (manual_busy && tracked == Some(&input));
                checkouts.push(AutoPullCheckout { input, busy });
            }
        }

        if let Some(input) = self.git_input() {
            let busy = manual_busy && tracked == Some(&input);
            checkouts.push(AutoPullCheckout { input, busy });
        }

        checkouts
    }
}

fn service_active(now: Instant, cx: &App) -> bool {
    cx.try_global::<AutoPullService>()
        .is_some_and(|service| service.active(now))
}

fn poll_service(
    window_id: EntityId,
    enabled: bool,
    checkouts: Vec<AutoPullCheckout>,
    now: Instant,
    cx: &mut App,
) -> Vec<Pulled> {
    let service = cx.default_global::<AutoPullService>();
    service.poll(window_id, enabled, checkouts, now)
}

#[cfg(test)]
mod tests;
