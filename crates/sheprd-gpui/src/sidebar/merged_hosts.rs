//! Cross-host, cross-backend project grouping shared by the classic sidebar and
//! Moonframe layouts when `[sidebar] merge_hosts = true`.
//!
//! Zero disk or Git I/O runs here: project identity is derived strictly from
//! prepared in-memory workspace metadata and cached pull-request URLs.

use crate::{
    app::InitialAppearance,
    config::{Config, preferences::Preference},
    window::{SheprdWindow, backend_label::WorkspaceBackend},
};
use gpui::{App, Context};
use sheprd_backend::TerminalBackend;
use sheprd_session::{Keeper, Workspace};
use std::collections::{HashMap, HashSet};

/// Raw workspace input collected across visible endpoints before grouping.
pub(crate) struct WorkspaceEntry<'a> {
    pub(crate) endpoint_index: usize,
    pub(crate) endpoint_id: &'a str,
    pub(crate) workspace: &'a Workspace,
    pub(crate) backend: WorkspaceBackend,
    pub(crate) pr_url: Option<&'a str>,
}

/// Resolved cross-host project identity and progressive-disclosure hints for one workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergedProjectMeta {
    /// Stable cross-host project identifier (`"sheprd-labs/sheprd"`, `"name:sheprd"`,
    /// or `"standalone:<endpoint>:<ws_id>"`).
    pub(crate) project_id: String,
    /// Human-readable project title (e.g. `"sheprd"` or `"herdr-gpui"`).
    pub(crate) project_name: String,
    /// Whether this workspace belongs to a Git project group (as opposed to a standalone folder).
    pub(crate) grouped: bool,
    /// Backend keeping this workspace (`herdr1`, `herdr2`, `tmux`).
    pub(crate) backend: WorkspaceBackend,
    /// Whether this row should display its host chip (project spans >1 host, or non-local host).
    pub(crate) show_host: bool,
    /// Whether this row should display its backend chip (project spans >1 backend).
    pub(crate) show_backend: bool,
    /// Number of distinct hosts participating in this project.
    pub(crate) host_count: usize,
    /// Number of distinct backends participating in this project.
    pub(crate) backend_count: usize,
}

/// Extracts a normalized `owner/repo` (or GitLab `group/subgroup/repo`) slug in
/// lowercase from a pull/merge request URL without touching disk or network.
pub(crate) fn normalize_remote_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let (_, path) = after_scheme.split_once('/')?;
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let repo_path = if let Some((before, _)) = path.split_once("/-/merge_requests/") {
        before
    } else if let Some((before, _)) = path.split_once("/pull/") {
        before
    } else if let Some((before, _)) = path.split_once("/pulls/") {
        before
    } else if let Some((before, _)) = path.split_once("/merge_requests/") {
        before
    } else {
        return None;
    };
    let clean = repo_path.trim_matches('/').trim_end_matches(".git");
    let parts: Vec<&str> = clean.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    Some(parts.join("/").to_ascii_lowercase())
}

fn remote_tail(slug: &str) -> Option<&str> {
    slug.rsplit('/').next().filter(|s| !s.is_empty())
}

/// Resolves cross-host project identities and progressive-disclosure flags for
/// every entry in `entries` in order.
pub(crate) fn resolve_merged_projects(entries: &[WorkspaceEntry<'_>]) -> Vec<MergedProjectMeta> {
    // Pass 1: propagate known remote slugs across all worktrees sharing `(endpoint_index, repo_key)`.
    let mut remote_by_repo_key: HashMap<(usize, String), String> = HashMap::new();
    let mut remote_by_tail: HashMap<String, Option<String>> = HashMap::new();

    for entry in entries {
        let Some(url) = entry.pr_url else {
            continue;
        };
        let Some(slug) = normalize_remote_from_url(url) else {
            continue;
        };
        if let Some(tree) = entry.workspace.worktree.as_ref()
            && !tree.key.is_empty()
        {
            remote_by_repo_key
                .entry((entry.endpoint_index, tree.key.clone()))
                .or_insert_with(|| slug.clone());
        }
        if let Some(tail) = remote_tail(&slug) {
            let tail_key = tail.to_owned();
            match remote_by_tail.get(&tail_key) {
                None => {
                    remote_by_tail.insert(tail_key, Some(slug));
                }
                Some(Some(existing)) if existing != &slug => {
                    // Ambiguous tail across two different orgs: never guess by tail.
                    remote_by_tail.insert(tail_key, None);
                }
                Some(_) => {}
            }
        }
    }

    // Pass 2: assign `(project_id, project_name, grouped)` to each entry.
    let mut raw: Vec<(String, String, bool)> = Vec::with_capacity(entries.len());
    let mut hosts_by_project: HashMap<String, HashSet<&str>> = HashMap::new();
    let mut backends_by_project: HashMap<String, HashSet<&'static str>> = HashMap::new();
    let mut preferred_name_by_project: HashMap<String, String> = HashMap::new();

    for entry in entries {
        let ws = entry.workspace;
        let (project_id, project_name, grouped) = if let Some(tree) = ws.worktree.as_ref() {
            let label = if !tree.label.is_empty() {
                tree.label.as_str()
            } else {
                ws.label.as_str()
            };
            let direct_remote = remote_by_repo_key
                .get(&(entry.endpoint_index, tree.key.clone()))
                .cloned()
                .or_else(|| entry.pr_url.and_then(normalize_remote_from_url));
            let resolved_remote = direct_remote.or_else(|| {
                let lower = label.to_ascii_lowercase();
                remote_by_tail.get(&lower).and_then(|v| v.clone())
            });
            if let Some(slug) = resolved_remote {
                let display = remote_tail(&slug).unwrap_or(label).to_owned();
                (slug, display, true)
            } else {
                (
                    format!("name:{}", label.to_ascii_lowercase()),
                    label.to_owned(),
                    true,
                )
            }
        } else if ws.branch.is_some() {
            let label = ws.label.as_str();
            let direct_remote = entry.pr_url.and_then(normalize_remote_from_url);
            let resolved_remote = direct_remote.or_else(|| {
                let lower = label.to_ascii_lowercase();
                remote_by_tail.get(&lower).and_then(|v| v.clone())
            });
            if let Some(slug) = resolved_remote {
                let display = remote_tail(&slug).unwrap_or(label).to_owned();
                (slug, display, true)
            } else {
                (
                    format!("name:{}", label.to_ascii_lowercase()),
                    label.to_owned(),
                    true,
                )
            }
        } else {
            (
                format!("standalone:{}:{}", entry.endpoint_id, ws.id),
                ws.label.clone(),
                false,
            )
        };

        preferred_name_by_project
            .entry(project_id.clone())
            .or_insert_with(|| project_name.clone());
        hosts_by_project
            .entry(project_id.clone())
            .or_default()
            .insert(entry.endpoint_id);
        backends_by_project
            .entry(project_id.clone())
            .or_default()
            .insert(entry.backend.name());
        raw.push((project_id, project_name, grouped));
    }

    // Pass 3: compute progressive-disclosure host/backend visibility flags.
    entries
        .iter()
        .zip(raw)
        .map(|(entry, (project_id, fallback_name, grouped))| {
            let host_count = hosts_by_project.get(&project_id).map_or(1, HashSet::len);
            let backend_count = backends_by_project.get(&project_id).map_or(1, HashSet::len);
            let project_name = preferred_name_by_project
                .get(&project_id)
                .cloned()
                .unwrap_or(fallback_name);
            let is_non_local = entry.endpoint_id != crate::endpoint::LOCAL;
            MergedProjectMeta {
                project_id,
                project_name,
                grouped,
                backend: entry.backend,
                show_host: host_count > 1 || is_non_local,
                show_backend: backend_count > 1,
                host_count,
                backend_count,
            }
        })
        .collect()
}

impl SheprdWindow {
    /// Whether cross-host project merging is active: requires both the
    /// experimental `moonframe_layouts` feature flag and `[sidebar] merge_hosts`
    /// set to `Merged` or `HideHost`.
    pub(crate) fn merge_hosts_active(&self) -> bool {
        self.config.features.moonframe_layouts && self.config.sidebar_style.merge_hosts.is_merged()
    }

    /// Whether merged-hosts mode hides host/backend sub-headers and host tags
    /// so every worktree lists directly beneath its project.
    pub(crate) fn merge_hosts_hides_host(&self) -> bool {
        self.merge_hosts_active() && self.config.sidebar_style.merge_hosts.hides_host()
    }

    /// Cycles `[sidebar] merge_hosts` (`By host` -> `Merged` -> `Hide host` -> `By host`),
    /// notifies immediately, and persists off the UI thread.
    pub(crate) fn toggle_merge_hosts(&mut self, cx: &mut Context<Self>) {
        let next = self.config.sidebar_style.merge_hosts.cycle();
        self.set_merge_hosts(next, cx);
    }

    /// Sets `[sidebar] merge_hosts` directly to `next`, notifies immediately,
    /// and persists off the UI thread.
    pub(crate) fn set_merge_hosts(
        &mut self,
        next: crate::config::MergeHosts,
        cx: &mut Context<Self>,
    ) {
        if self.config.sidebar_style.merge_hosts == next {
            return;
        }
        self.config.sidebar_style.merge_hosts = next;
        if cx.has_global::<InitialAppearance>() {
            cx.global_mut::<InitialAppearance>()
                .config
                .sidebar_style
                .merge_hosts = next;
        }
        cx.notify();
        let save = cx
            .background_executor()
            .spawn(async move { Config::save_preference(Preference::SidebarMergeHosts(next)) });
        cx.spawn(async move |_, _| {
            if let Err(error) = save.await {
                tracing::warn!(%error, "Could not save sidebar merge_hosts preference");
            }
        })
        .detach();
    }

    /// Resolves `workspace`'s terminal backend using the window's existing backend classifier,
    /// falling back to Herdr 1 / Herdr 2 from its `Keeper` when no open tabs exist yet.
    pub(crate) fn merged_workspace_backend(
        &self,
        endpoint_index: usize,
        workspace: &Workspace,
        cx: &App,
    ) -> WorkspaceBackend {
        self.workspace_backend(endpoint_index, workspace.keeper, &workspace.id, cx)
            .unwrap_or(match workspace.keeper {
                Keeper::Herdr1 => WorkspaceBackend::Single(TerminalBackend::Herdr),
                Keeper::App => WorkspaceBackend::Single(TerminalBackend::Core),
            })
    }

    /// Cached pull-request URL for `(endpoint_index, workspace)`, if already in memory.
    pub(crate) fn cached_pr_url(
        &self,
        endpoint_index: usize,
        endpoint_id: &str,
        workspace: &Workspace,
        cx: &App,
    ) -> Option<String> {
        if let Some(pr_view) = self.endpoint_pr_view(endpoint_index)
            && let (Some(tree), Some(branch)) =
                (workspace.worktree.as_ref(), workspace.branch.as_deref())
            && let Some(pr) = self.menu.pr_cache.peek(&pr_view, &tree.key, branch)
            && !pr.url.is_empty()
        {
            return Some(pr.url.clone());
        }
        self.closed_project(endpoint_id, &workspace.id, cx)
            .and_then(|project| project.pr.as_ref().map(|pr| pr.url.clone()))
            .filter(|url| !url.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sheprd_backend::AgentStatus;
    use sheprd_session::Worktree;

    fn ws(id: &str, repo_key: &str, repo_label: &str, linked: bool, keeper: Keeper) -> Workspace {
        Workspace {
            ahead_behind: None,
            branch: Some("main".into()),
            cwd: format!("/src/{repo_label}/{id}"),
            custom_label: false,
            id: id.into(),
            keeper,
            label: id.into(),
            status: AgentStatus::Idle,
            tabs: Vec::new(),
            tokens: Vec::new(),
            worktree: Some(Worktree {
                key: repo_key.into(),
                label: repo_label.into(),
                linked,
            }),
        }
    }

    #[test]
    fn normalizes_github_and_gitlab_pr_urls() {
        assert_eq!(
            normalize_remote_from_url("https://github.com/Sheprd-Labs/sheprd/pull/1935"),
            Some("sheprd-labs/sheprd".into())
        );
        assert_eq!(
            normalize_remote_from_url("https://gitlab.com/org/team/repo/-/merge_requests/42"),
            Some("org/team/repo".into())
        );
        assert_eq!(normalize_remote_from_url("not-a-url"), None);
    }

    #[test]
    fn merges_same_remote_across_different_folder_names_hosts_and_backends() {
        let local_h1 = ws(
            "w1",
            "/Users/me/herdr-gpui/.git", // i18n: data
            "herdr-gpui",
            false,
            Keeper::Herdr1,
        );
        let local_h2 = ws(
            "w2",
            "/Users/me/herdr-gpui/.git", // i18n: data
            "herdr-gpui",
            true,
            Keeper::App,
        );
        let remote_tmux = ws("w3", "/home/dev/sheprd/.git", "sheprd", true, Keeper::App);

        let entries = vec![
            WorkspaceEntry {
                endpoint_index: 0,
                endpoint_id: "local",
                workspace: &local_h1,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: Some("https://github.com/sheprd-labs/sheprd/pull/1935"),
            },
            WorkspaceEntry {
                endpoint_index: 0,
                endpoint_id: "local",
                workspace: &local_h2,
                backend: WorkspaceBackend::Single(TerminalBackend::Core),
                pr_url: None,
            },
            WorkspaceEntry {
                endpoint_index: 1,
                endpoint_id: "ssh:studio",
                workspace: &remote_tmux,
                backend: WorkspaceBackend::Single(TerminalBackend::Tmux),
                pr_url: None,
            },
        ];

        let meta = resolve_merged_projects(&entries);
        assert_eq!(meta.len(), 3);
        assert_eq!(meta[0].project_id, "sheprd-labs/sheprd");
        assert_eq!(meta[1].project_id, "sheprd-labs/sheprd");
        assert_eq!(meta[2].project_id, "sheprd-labs/sheprd");
        assert_eq!(meta[0].project_name, "sheprd");
        assert_eq!(meta[0].host_count, 2);
        assert_eq!(meta[0].backend_count, 3);
        assert!(meta[0].show_host && meta[0].show_backend);
        assert!(meta[2].show_host && meta[2].show_backend);
    }

    #[test]
    fn progressive_disclosure_hides_host_and_backend_chips_for_single_local_backend() {
        let a = ws("w1", "/src/app/.git", "app", false, Keeper::Herdr1);
        let b = ws("w2", "/src/app/.git", "app", true, Keeper::Herdr1);
        let entries = vec![
            WorkspaceEntry {
                endpoint_index: 0,
                endpoint_id: "local",
                workspace: &a,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: None,
            },
            WorkspaceEntry {
                endpoint_index: 0,
                endpoint_id: "local",
                workspace: &b,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: None,
            },
        ];
        let meta = resolve_merged_projects(&entries);
        assert!(!meta[0].show_host);
        assert!(!meta[0].show_backend);
    }

    #[test]
    fn ambiguous_remote_tails_do_not_collide_with_unprobed_checkouts() {
        let org_a = ws("w1", "/a/docs/.git", "docs", false, Keeper::Herdr1);
        let org_b = ws("w2", "/b/docs/.git", "docs", false, Keeper::Herdr1);
        let local_plain = ws("w3", "/c/docs/.git", "docs", false, Keeper::Herdr1);
        let entries = vec![
            WorkspaceEntry {
                endpoint_index: 0,
                endpoint_id: "local",
                workspace: &org_a,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: Some("https://github.com/org-a/docs/pull/1"),
            },
            WorkspaceEntry {
                endpoint_index: 1,
                endpoint_id: "ssh:b",
                workspace: &org_b,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: Some("https://github.com/org-b/docs/pull/2"),
            },
            WorkspaceEntry {
                endpoint_index: 2,
                endpoint_id: "ssh:c",
                workspace: &local_plain,
                backend: WorkspaceBackend::Single(TerminalBackend::Herdr),
                pr_url: None,
            },
        ];
        let meta = resolve_merged_projects(&entries);
        assert_eq!(meta[0].project_id, "org-a/docs");
        assert_eq!(meta[1].project_id, "org-b/docs");
        assert_eq!(meta[2].project_id, "name:docs");
    }
}
