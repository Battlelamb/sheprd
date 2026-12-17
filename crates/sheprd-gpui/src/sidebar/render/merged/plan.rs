//! Shared merged-hosts tree planner used by both `render_merged_spaces` and
//! `sidebar_workspaces`, so keyboard shortcuts and range selection always match
//! the exact rendered row order and project/subgroup fold state.

use super::super::super::{
    merged_hosts::{MergedProjectMeta, WorkspaceEntry, resolve_merged_projects},
    order::WorkspaceRow,
    workspaces::workspace_entries,
};
use crate::{
    SheprdWindow, endpoint::Endpoint, session_model::Sessions,
    window::backend_label::WorkspaceBackend,
};
use gpui::App;
use std::collections::HashMap;

/// One host (or host + backend) sub-group under a merged project header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProjectSubgroup {
    /// Stable suffix for element IDs, debug selectors, and fold keys.
    pub(super) id: String,
    /// Compact label drawn on the sub-header (`"Local · H1"`, `"studio"`, `"H2"`, …).
    pub(super) label: String,
    /// Position of the owning host in `hosts`.
    pub(super) host_pos: usize,
    /// Indices into `flat_refs` / `resolved` in first-seen order.
    pub(super) indices: Vec<usize>,
}

/// Partitions a multi-workspace project's entries into host / backend sub-groups
/// in first-seen order when the project spans more than one host or backend.
/// Returns an empty vector when every worktree shares one host and one backend,
/// so the caller renders them directly beneath the project header.
pub(super) fn project_subgroups(
    indices: &[usize],
    multi_host: bool,
    multi_backend: bool,
    mut describe: impl FnMut(usize) -> (usize, String, String, WorkspaceBackend),
) -> Vec<ProjectSubgroup> {
    if !multi_host && !multi_backend {
        return Vec::new();
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, ProjectSubgroup> = HashMap::new();
    for &flat_idx in indices {
        let (host_pos, endpoint_id, endpoint_label, backend) = describe(flat_idx);
        let (id, label) = match (multi_host, multi_backend) {
            (true, true) => (
                format!("{endpoint_id}:{}", backend.name()),
                format!("{endpoint_label} · {}", backend.short_label()),
            ),
            (true, false) => (endpoint_id, endpoint_label),
            (false, true) => (
                format!("{endpoint_id}:{}", backend.name()),
                backend.short_label().to_owned(),
            ),
            (false, false) => unreachable!(),
        };
        let entry = by_key.entry(id.clone()).or_insert_with(|| {
            order.push(id.clone());
            ProjectSubgroup {
                id,
                label,
                host_pos,
                indices: Vec::new(),
            }
        });
        entry.indices.push(flat_idx);
    }
    order
        .into_iter()
        .filter_map(|key| by_key.remove(&key))
        .collect()
}

pub(super) struct MergedHost<'a> {
    pub(super) index: usize,
    pub(super) endpoint: &'a Endpoint,
    pub(super) selected: bool,
    pub(super) sessions: Sessions,
    pub(super) session: sheprd_session::Session,
    pub(super) sharing: crate::shared_checkout::HostSharing,
    pub(super) entries: Vec<(usize, bool)>,
    pub(super) backends: Vec<WorkspaceBackend>,
    pub(super) pr_urls: Vec<Option<String>>,
}

pub(super) struct FlatRef {
    pub(super) host_pos: usize,
    pub(super) ws_index: usize,
    pub(super) child: bool,
}

pub(super) struct MergedSubgroup {
    pub(super) group: ProjectSubgroup,
    pub(super) fold_key: String,
    pub(super) folded: bool,
}

pub(super) struct MergedBatch {
    pub(super) subgroup: Option<MergedSubgroup>,
    pub(super) indices: Vec<usize>,
}

pub(super) struct MergedProject {
    pub(super) project_id: String,
    pub(super) first_idx: usize,
    pub(super) indices: Vec<usize>,
    pub(super) show_header: bool,
    pub(super) fold_key: String,
    pub(super) folded: bool,
    pub(super) multi_host: bool,
    pub(super) inline_backend: bool,
    pub(super) batches: Vec<MergedBatch>,
}

pub(super) struct MergedPlan<'a> {
    pub(super) hosts: Vec<MergedHost<'a>>,
    pub(super) flat_refs: Vec<FlatRef>,
    pub(super) resolved: Vec<MergedProjectMeta>,
    pub(super) projects: Vec<MergedProject>,
    pub(super) hide_host: bool,
}

impl<'a> MergedPlan<'a> {
    pub(super) fn build(window: &'a SheprdWindow, cx: &App) -> Self {
        let mut hosts = Vec::new();
        for (index, endpoint) in window.displayed_devices() {
            if !endpoint.enabled || !window.device_visible(&endpoint.id) {
                continue;
            }
            let sessions = window.sidebar_sessions(index, cx);
            if sessions.is_empty() {
                continue;
            }
            let session = sessions.merged().into_owned();
            let entries = workspace_entries(&session.workspaces);
            let backends: Vec<WorkspaceBackend> = entries
                .iter()
                .map(|(row, _)| {
                    window.merged_workspace_backend(index, &session.workspaces[*row], cx)
                })
                .collect();
            let pr_urls: Vec<Option<String>> = entries
                .iter()
                .map(|(row, _)| {
                    window.cached_pr_url(index, &endpoint.id, &session.workspaces[*row], cx)
                })
                .collect();
            hosts.push(MergedHost {
                index,
                endpoint,
                selected: index == window.selected_endpoint,
                sessions,
                sharing: crate::shared_checkout::HostSharing::of_sessions([&session]),
                session,
                entries,
                backends,
                pr_urls,
            });
        }

        let mut flat_refs = Vec::new();
        let mut flat_entries = Vec::new();
        for (host_pos, host) in hosts.iter().enumerate() {
            for (pos, &(ws_index, child)) in host.entries.iter().enumerate() {
                flat_refs.push(FlatRef {
                    host_pos,
                    ws_index,
                    child,
                });
                flat_entries.push(WorkspaceEntry {
                    endpoint_index: host.index,
                    endpoint_id: &host.endpoint.id,
                    workspace: &host.session.workspaces[ws_index],
                    backend: host.backends[pos],
                    pr_url: host.pr_urls[pos].as_deref(),
                });
            }
        }
        let resolved = resolve_merged_projects(&flat_entries);

        // Preserve first-seen project order while grouping all worktrees under each project.
        let mut project_order: Vec<String> = Vec::new();
        let mut by_project: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, meta) in resolved.iter().enumerate() {
            let group = by_project
                .entry(meta.project_id.clone())
                .or_insert_with(|| {
                    project_order.push(meta.project_id.clone());
                    Vec::new()
                });
            group.push(idx);
        }

        let hide_host = window.config.sidebar_style.merge_hosts.hides_host();
        let mut projects = Vec::with_capacity(project_order.len());
        for project_id in project_order {
            let Some(indices) = by_project.remove(&project_id) else {
                continue;
            };
            let Some(&first_idx) = indices.first() else {
                continue;
            };
            let first_meta = &resolved[first_idx];
            let show_header = first_meta.grouped && indices.len() > 1;
            let fold_key = format!("merged:{project_id}");
            let folded = show_header && window.collapsed_repos.contains(&fold_key);
            let multi_host = first_meta.host_count > 1;
            // Backend subheaders would split a linked checkout between
            // keepers. Show backend labels inline for that project instead.
            let multi_backend = first_meta.backend_count > 1
                && !indices.iter().any(|&i| {
                    let item = &flat_refs[i];
                    let host = &hosts[item.host_pos];
                    crate::worktree_identity::is_linked(&host.session.workspaces[item.ws_index])
                        && host.sharing.mark(0, item.ws_index).is_some()
                });

            let batches = if folded {
                Vec::new()
            } else {
                let subgroups = if show_header && !hide_host {
                    project_subgroups(&indices, multi_host, multi_backend, |flat_idx| {
                        let host_pos = flat_refs[flat_idx].host_pos;
                        let endpoint = hosts[host_pos].endpoint;
                        (
                            host_pos,
                            endpoint.id.clone(),
                            endpoint.label.clone(),
                            resolved[flat_idx].backend,
                        )
                    })
                } else {
                    Vec::new()
                };
                if subgroups.is_empty() {
                    vec![MergedBatch {
                        subgroup: None,
                        indices: indices.clone(),
                    }]
                } else {
                    subgroups
                        .into_iter()
                        .map(|group| {
                            let sub_fold_key = format!("merged-sub:{project_id}:{}", group.id);
                            let sub_folded = window.collapsed_repos.contains(&sub_fold_key);
                            let members = group.indices.clone();
                            MergedBatch {
                                subgroup: Some(MergedSubgroup {
                                    group,
                                    fold_key: sub_fold_key,
                                    folded: sub_folded,
                                }),
                                indices: members,
                            }
                        })
                        .collect()
                }
            };

            projects.push(MergedProject {
                project_id,
                first_idx,
                indices,
                show_header,
                fold_key,
                folded,
                multi_host,
                inline_backend: !hide_host && first_meta.backend_count > 1 && !multi_backend,
                batches,
            });
        }

        Self {
            hosts,
            flat_refs,
            resolved,
            projects,
            hide_host,
        }
    }

    /// Visible workspace rows in rendered top-to-bottom order, omitting rows
    /// inside folded projects or folded host/backend sub-groups.
    pub(super) fn visible_workspaces(&self) -> Vec<WorkspaceRow> {
        let mut rows = Vec::new();
        for project in &self.projects {
            if project.folded {
                continue;
            }
            for batch in &project.batches {
                if batch.subgroup.as_ref().is_some_and(|sub| sub.folded) {
                    continue;
                }
                for &flat_idx in &batch.indices {
                    let item = &self.flat_refs[flat_idx];
                    let host = &self.hosts[item.host_pos];
                    rows.push((
                        host.index,
                        host.session.workspaces[item.ws_index].id.clone(),
                    ));
                }
            }
        }
        rows
    }
}

impl SheprdWindow {
    /// Visible workspace rows for the merged-hosts sidebar in rendered order,
    /// respecting both project folds and host/backend sub-group folds.
    pub(in crate::sidebar) fn merged_sidebar_workspaces(&self, cx: &App) -> Vec<WorkspaceRow> {
        MergedPlan::build(self, cx).visible_workspaces()
    }
}
