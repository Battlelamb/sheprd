//! Every device the sidebar lists, for a host's layout: its header (name,
//! connection, load, folded or not) and the rows under it, each with what
//! the window's own row shows, in the order and with the folds it shows them.
//! Rows come from each device's sessions, as the window's own sidebar reads
//! them: Herdr 1's workspaces, then those the app keeps for herdr-core.

use super::{hex, status_name};
use crate::sidebar::{
    cell::Fold,
    merged_hosts::{MergedProjectMeta, WorkspaceEntry, resolve_merged_projects},
    repository,
    row::shared_mark::SharedMark,
};
use crate::window::backend_label::WorkspaceBackend;
use crate::{
    config::status_bar::Detail,
    endpoint::Endpoint,
    session_model::Sessions,
    shared_checkout::HostSharing,
    sidebar::workspaces::{
        displayed_workspace_status, visible_workspace_entries, workspace_badge_with_saved_pr,
        workspace_entries, workspace_label, workspace_note,
    },
    window::SheprdWindow,
};
use gpui::App;
use serde_json::{Value, json};
use sheprd_session::{Keeper, Workspace};
use std::path::Path;
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};

/// One row's place: its device, the repository it folds when it heads a
/// group of linked worktrees, and whether it shows as focused.
struct Place<'a> {
    index: usize,
    endpoint: &'a Endpoint,
    group: Option<String>,
    collapsed: &'a HashSet<String>,
    muted: bool,
    focused: bool,
    number: usize,
    /// The status its dot shows: a folded group's most urgent, when the
    /// config shows statuses inline, as the window's own row does.
    status: sheprd_client::protocol::AgentStatus,
    /// The checkout it shares with another workspace, if it does.
    shared: Option<SharedMark>,
}

impl SheprdWindow {
    /// The window's folds and devices, as one number: equal numbers say no
    /// header or group was folded and no device's sessions changed. Read on
    /// every notification, so it allocates nothing.
    pub(super) fn hosted_devices_stamp(&self) -> u64 {
        let mut stamp = 0u64;
        let mut mix = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            value(&mut hasher);
            // A sum, so the sets' order does not count.
            stamp = stamp.wrapping_add(hasher.finish());
        };
        let host_mark = self.sidebar_host_marks();
        for (index, endpoint) in self.endpoints.iter().enumerate() {
            let live = if index == self.selected_endpoint {
                &self.live
            } else {
                &endpoint.live
            };
            let snapshot = live
                .snapshot
                .as_ref()
                .map(|snapshot| std::sync::Arc::as_ptr(snapshot) as usize);
            mix(&|hasher| {
                (
                    index,
                    &endpoint.id,
                    endpoint.collapsed,
                    endpoint.enabled,
                    host_mark(endpoint, index == self.selected_endpoint),
                    self.config.show_repository_icons,
                    snapshot,
                )
                    .hash(hasher);
                self.endpoint_online(index).hash(hasher);
            });
            for key in &endpoint.collapsed_repos {
                mix(&|hasher| (index, key).hash(hasher));
            }
        }
        for key in &self.collapsed_repos {
            mix(&|hasher| ("local", key).hash(hasher));
        }
        // The workspaces the app keeps for herdr-core, and the one in front.
        let core = self
            .sessions(self.selected_endpoint)
            .core
            .as_ref()
            .map(|session| std::sync::Arc::as_ptr(session) as usize);
        let front = self.kept_in_front();
        mix(&|hasher| (core, front).hash(hasher));
        stamp
    }

    /// Each listed device's load by its id, as its row in the sidebar
    /// shows it: see [`Self::hosted_device_load`].
    pub(super) fn hosted_device_loads(&self) -> Value {
        Value::Object(
            self.displayed_devices()
                .into_iter()
                .filter(|(_, endpoint)| self.device_visible(&endpoint.id))
                .filter_map(|(_, endpoint)| {
                    Some((endpoint.id.clone(), self.hosted_device_load(endpoint)?))
                })
                .collect(),
        )
    }

    /// As the classic row: CPU and memory, the GPU's line, and disk space
    /// when the sidebar shows them. `sidebar_load` chooses shares beside the
    /// name, or lines under it with their graphs and meters.
    fn hosted_device_load(&self, endpoint: &Endpoint) -> Option<Value> {
        let detail = self.config.sidebar_load;
        let (load, gpu, disk) = (
            self.config.show_system_load.then_some(detail),
            self.config.show_sidebar_gpu_load.then_some(detail),
            self.config.show_sidebar_disk_space.then_some(detail),
        );
        crate::usage::Host::load_of(&endpoint.connection.target)
            .filter(|_| load.is_some() || gpu.is_some() || disk.is_some())
            .and_then(|host| self.system_load.get(&host))
            .map(|reading| crate::system_load::host_load(reading, &self.theme, load, gpu, disk))
    }

    /// Each device the sidebar lists, in its order, with its rows.
    pub(super) fn hosted_devices(&self, cx: &App) -> Vec<Value> {
        let multi = self.endpoints.len() > 1;
        let host_mark = self.sidebar_host_marks();
        self.displayed_devices()
            .into_iter()
            .filter(|(_, endpoint)| self.device_visible(&endpoint.id))
            .map(|(index, endpoint)| {
                let selected = index == self.selected_endpoint;
                let detail = self.config.sidebar_load;
                let folded = multi && endpoint.collapsed;
                let sessions = self.sidebar_sessions(index, cx);
                let rows = if folded {
                    Vec::new()
                } else {
                    self.hosted_rows(index, endpoint, &sessions, cx)
                };
                let mark = host_mark(endpoint, selected);
                #[cfg(feature = "moonframe")]
                let groups = super::group_actions::for_endpoint(endpoint, cx).map(|groups| groups.entries().iter().map(|group| {
                    let hue = f32::from((group.id.as_u128() >> 112) as u16) / 65_536.;
                    let rgb = gpui::Rgba::from(gpui::Hsla { h: hue, s: 0.65, l: 0.55, a: 1. });
                    json!({"id":group.id, "name":group.name, "folded":group.folded,"color":hex(self.theme.ink(u32::from(rgb) >> 8))})
                }).collect::<Vec<_>>());
                #[cfg(not(feature = "moonframe"))]
                let groups: Option<Vec<Value>> = None;
                json!({
                    "wash": mark.wash.map(|wash| format!("#{:06x}{:02x}", wash.color, wash.alpha)),
                    "opacity": mark.opacity(),
                    "collapsed": folded,
                    "connected": self.endpoint_online(index),
                    "enabled": endpoint.enabled,
                    "id": endpoint.id,
                    "label": endpoint.label,
                    // Whether the load takes lines of its own under the name.
                    "load_lines": detail == Detail::Detailed,
                    "removing": self.device_removing(endpoint),
                    "search": search_rows(endpoint, &sessions, cx),
                    "project_groups": groups,
                    "selected": selected,
                    "workspaces": rows,
                })
            })
            .collect()
    }

    /// Every workspace for Moonframe layouts, plus resolved cross-host project
    /// metadata indexed by `(endpoint_id, workspace_id)`.
    ///
    /// When `[sidebar] merge_hosts = true`, combines all visible hosts and
    /// backends (Herdr 1, Herdr 2, tmux) into one unified workspace list;
    /// otherwise scopes to the currently selected device.
    pub(super) fn hosted_workspaces_and_meta(
        &self,
        cx: &App,
    ) -> (Vec<Value>, HashMap<(String, String), MergedProjectMeta>) {
        let endpoint_indices: Vec<usize> = if self.merge_hosts_active() {
            self.displayed_devices()
                .into_iter()
                .filter(|(_, endpoint)| self.device_visible(&endpoint.id))
                .map(|(index, _)| index)
                .collect()
        } else {
            self.endpoints
                .get(self.selected_endpoint)
                .map(|_| vec![self.selected_endpoint])
                .unwrap_or_default()
        };

        let kept_front = self.kept_in_front();
        struct PreparedEndpoint<'a> {
            index: usize,
            endpoint: &'a Endpoint,
            selected: bool,
            session: sheprd_session::Session,
            silenced: HashSet<String>,
            entries: Vec<(usize, bool)>,
            backends: Vec<WorkspaceBackend>,
            pr_urls: Vec<Option<String>>,
        }

        let mut prepared = Vec::with_capacity(endpoint_indices.len());
        for index in endpoint_indices {
            let Some(endpoint) = self.endpoints.get(index) else {
                continue;
            };
            let sessions = self.sidebar_sessions(index, cx);
            let session = sessions.merged().into_owned();
            let entries = workspace_entries(&session.workspaces);
            let backends: Vec<WorkspaceBackend> = entries
                .iter()
                .map(|(row, _)| self.merged_workspace_backend(index, &session.workspaces[*row], cx))
                .collect();
            let pr_urls: Vec<Option<String>> = entries
                .iter()
                .map(|(row, _)| {
                    self.cached_pr_url(index, &endpoint.id, &session.workspaces[*row], cx)
                })
                .collect();
            prepared.push(PreparedEndpoint {
                index,
                endpoint,
                selected: index == self.selected_endpoint,
                session,
                silenced: self.silenced(endpoint, cx),
                entries,
                backends,
                pr_urls,
            });
        }

        let mut flat_entries = Vec::new();
        for item in &prepared {
            for (pos, (row, _)) in item.entries.iter().enumerate() {
                flat_entries.push(WorkspaceEntry {
                    endpoint_index: item.index,
                    endpoint_id: &item.endpoint.id,
                    workspace: &item.session.workspaces[*row],
                    backend: item.backends[pos],
                    pr_url: item.pr_urls[pos].as_deref(),
                });
            }
        }
        let mut resolved = resolve_merged_projects(&flat_entries);
        if self.merge_hosts_hides_host() {
            for meta in &mut resolved {
                meta.show_host = false;
                meta.show_backend = false;
            }
        }

        let none = HashSet::new();
        let mut rows = Vec::with_capacity(resolved.len());
        let mut meta_map = HashMap::with_capacity(resolved.len());
        let mut cursor = 0usize;
        let mut number = 1usize;

        for item in &prepared {
            let sharing = HostSharing::of_sessions([&item.session]);
            let activity = self.device_activity(
                item.index,
                item.endpoint,
                item.selected,
                &item.session,
                kept_front,
                cx,
            );
            for &(row, child) in &item.entries {
                let workspace = &item.session.workspaces[row];
                let meta = &resolved[cursor];
                cursor += 1;
                let front = item
                    .selected
                    .then(|| Sessions::front_of(workspace.keeper, &item.session, kept_front))
                    .flatten();
                let place = Place {
                    index: item.index,
                    endpoint: item.endpoint,
                    group: None,
                    collapsed: &none,
                    muted: item.silenced.contains(&workspace.id),
                    focused: front == Some(workspace.id.as_str()),
                    number,
                    status: workspace.status,
                    shared: SharedMark::of(&sharing, 0, row),
                };
                number += 1;
                rows.push(self.hosted_row(workspace, child, &place, &activity, Some(meta), cx));
                meta_map.insert(
                    (item.endpoint.id.clone(), workspace.id.clone()),
                    meta.clone(),
                );
            }
        }
        (rows, meta_map)
    }

    /// The workspaces of `endpoint` whose notifications are muted. Mutes are
    /// kept per Herdr 1 daemon; a device without one has none.
    fn silenced(&self, endpoint: &Endpoint, cx: &App) -> HashSet<String> {
        let index = self.endpoints.iter().position(|e| e.id == endpoint.id);
        let live = match index {
            Some(index) if index == self.selected_endpoint => &self.live,
            _ => &endpoint.live,
        };
        let Some(snapshot) = live.snapshot.as_deref() else {
            return HashSet::new();
        };
        let silenced = crate::notification_mutes::Mutes::silenced_in(cx, endpoint, snapshot);
        snapshot
            .workspaces
            .iter()
            .map(|workspace| &workspace.workspace_id)
            .filter(|id| silenced.workspace(id))
            .cloned()
            .collect()
    }

    /// A device's rows as its section lists them: each session's workspaces,
    /// linked worktrees under their checkout, and none of a folded group's.
    fn hosted_rows(
        &self,
        index: usize,
        endpoint: &Endpoint,
        sessions: &Sessions,
        cx: &App,
    ) -> Vec<Value> {
        let collapsed = if index == 0 {
            &self.collapsed_repos
        } else {
            &endpoint.collapsed_repos
        };
        let silenced = self.silenced(endpoint, cx);
        let selected = index == self.selected_endpoint;
        let kept_front = self.kept_in_front();
        let mut rows = Vec::new();
        // Both keepers' workspaces as one list, as the sidebar lays them out.
        let session = sessions.merged();
        let sharing = HostSharing::of_sessions([&*session]);
        let activity = self.device_activity(index, endpoint, selected, &session, kept_front, cx);
        let folder_statuses = crate::sidebar::workspaces::FolderStatuses::of(
            &session.workspaces,
            collapsed,
            &self.config.sidebar_style.workspace_groups,
        );
        let entries = visible_workspace_entries(
            &session.workspaces,
            collapsed,
            &self.config.sidebar_style.workspace_groups,
        );
        for (number, (row, child, group)) in (1..).zip(entries) {
            let workspace = &session.workspaces[row];
            let front = selected
                .then(|| Sessions::front_of(workspace.keeper, &session, kept_front))
                .flatten();
            let place = Place {
                index,
                endpoint,
                group,
                collapsed,
                muted: silenced.contains(&workspace.id),
                focused: front == Some(workspace.id.as_str()),
                number,
                status: if self.config.usage.inline {
                    displayed_workspace_status(
                        &session.workspaces,
                        workspace,
                        collapsed,
                        &folder_statuses,
                    )
                } else {
                    workspace.status
                },
                shared: SharedMark::of(&sharing, 0, row),
            };
            rows.push(self.hosted_row(workspace, child, &place, &activity, None, cx));
        }
        rows
    }

    /// One row: what the window's row shows, its device, and its fold.
    fn hosted_row(
        &self,
        workspace: &Workspace,
        child: bool,
        place: &Place<'_>,
        activity: &crate::project_activity::DeviceActivity<'_>,
        merged: Option<&MergedProjectMeta>,
        cx: &App,
    ) -> Value {
        let origin = self
            .workspace_origin(place.index, workspace, cx)
            .map(|origin| {
                json!({
                    "kind": origin.kind.as_str(),
                    "identifier": origin.identifier,
                    "title": origin.title,
                })
            });
        let closed = self.closed_project(&place.endpoint.id, &workspace.id, cx);
        let retained = closed.is_some();
        let local_folder = (place.endpoint.id == crate::endpoint::LOCAL
            && !place.endpoint.connection.target.is_remote()
            && (workspace.keeper == Keeper::App || self.local_git_endpoint(place.index))
            && !retained)
            .then_some(&workspace.cwd);
        // Only the focused checkout is measured: its size is what the Details
        // pane shows. The scan runs off the UI thread and answers later.
        let project_size = if place.focused
            && self.details_position.visible()
            && self.config.features.moonframe_tools
        {
            local_folder.and_then(|folder| crate::project_size::of(Path::new(folder)))
        } else {
            None
        };
        // A session left alone for a week, with nothing running in it, recedes
        // in the sidebar; the user still sees it is there.
        let dormant = activity.dormant(workspace, retained, place.focused, place.status);
        let saved_pr = closed.as_ref().and_then(|project| project.pr.as_ref());
        let note = workspace_note(
            workspace,
            crate::worktree_notes::Notes::of(cx),
            &place.endpoint.id,
        );
        let pr_view = self.endpoint_pr_view(place.index);
        let badge = workspace_badge_with_saved_pr(
            workspace,
            pr_view.as_ref().map(|view| (&self.menu.pr_cache, view)),
            saved_pr,
            // Only this computer's checkouts are probed; a remote one with
            // the same repository and branch is another checkout.
            (
                (place.index == 0).then_some(&self.git),
                self.config.sidebar_style.change_counts,
            ),
            (&self.teleport_marks, &place.endpoint.id),
            (note, place.muted),
            &self.theme,
        );
        let (ahead, behind) = workspace.ahead_behind.unwrap_or((0, 0));
        let tree = workspace.worktree.as_ref();
        let tile = repository::name(workspace)
            .filter(|_| self.config.show_repository_icons)
            .map(|name| {
                let tile = repository::Tile::new(name, &self.theme);
                json!({
                    "letters": tile.letters.as_str(),
                    "background": hex(tile.background),
                    "foreground": hex(tile.foreground),
                })
            });
        let counts = badge.as_ref().and_then(|badge| badge.counts.as_ref());
        let pr = badge.as_ref().and_then(|badge| badge.pr.as_ref());
        let collapsed = place
            .group
            .as_ref()
            .is_some_and(|key| place.collapsed.contains(key));
        #[cfg(feature = "moonframe")]
        let group = super::group_actions::for_endpoint(place.endpoint, cx);
        #[cfg(feature = "moonframe")]
        let project_key = group.and_then(|_| super::group_actions::project_key(workspace));
        #[cfg(feature = "moonframe")]
        let session = group.and_then(|g| g.workspace_group(Path::new(&workspace.cwd)));
        // The saved placement, as the native sidebar reads it: a linked
        // worktree placed on its own lists there rather than with its
        // project. A group's own workspace stays out of its member list.
        #[cfg(feature = "moonframe")]
        let membership = group
            .filter(|_| session.is_none())
            .and_then(|g| g.member(workspace))
            .map(|(id, _)| id);
        #[cfg(not(feature = "moonframe"))]
        let (membership, session): (Option<uuid::Uuid>, Option<uuid::Uuid>) = (None, None);
        #[cfg(not(feature = "moonframe"))]
        let project_key: Option<&str> = None;
        let mut row = json!({
            "project_key": project_key,
            "local_folder": local_folder,
            "project_size": project_size,
            "project_group": membership, "group_session": session,
            "added": counts.map(|counts| counts.additions.clone()),
            "agent_status": status_name(place.status),
            "ahead": ahead,
            "behind": behind,
            "branch": workspace.branch,
            "child": child,
            "collapsed": collapsed,
            "fold_glyph": place.group.as_ref().map(|_| Fold::glyph(collapsed)),
            "dirty": badge.as_ref().is_some_and(|badge| badge.dirty),
            "dormant": dormant,
            "endpoint": place.endpoint.id,
            "focused": place.focused,
            "group": place.group,
            "id": workspace.id,
            "kept": workspace.keeper == Keeper::App,
            "label": workspace_label(workspace, child),
            "linked": tree.is_some_and(|tree| tree.linked),
            "local_counts": counts.is_some_and(|counts| counts.local),
            "muted": place.muted,
            "note": note,
            "number": place.number,
            "origin": origin,
            "pr": pr.map(|pr| pr.number.clone()),
            // The number's color says the pull request's state, as the row's
            // own badge does.
            "pr_color": pr.map(|pr| hex(pr.color)),
            "retained": retained,
            "removed": counts.map(|counts| counts.deletions.clone()),
            "repo": tree.map(|tree| tree.label.clone()),
            "repo_tile": tile,
            "repo_key": tree.map(|tree| tree.key.clone()),
            "teleported": badge.as_ref().is_some_and(|badge| badge.teleported),
            // On a checkout another workspace shares: `checkout`, or
            // `contended` while agents work in both, with the other's name.
            "shared_checkout": place.shared.as_ref().map(|shared| shared.sharing.name()),
            "shared_with": place.shared.as_ref().map(|shared| shared.partner.as_str()),
        });
        if let (Some(meta), Some(map)) = (merged, row.as_object_mut()) {
            map.insert("host".into(), json!(place.endpoint.label));
            map.insert("backend".into(), json!(meta.backend.name()));
            map.insert("backend_label".into(), json!(meta.backend.short_label()));
            map.insert("project_id".into(), json!(meta.project_id));
            map.insert("project_name".into(), json!(meta.project_name));
            map.insert("show_host".into(), json!(meta.show_host));
            map.insert("show_backend".into(), json!(meta.show_backend));
            if meta.host_count > 1 {
                map.insert("host_count".into(), json!(meta.host_count));
            }
            if meta.backend_count > 1 {
                map.insert("backend_count".into(), json!(meta.backend_count));
            }
        }
        row
    }
}

/// Every workspace of a device, folded or not, with what the sidebar's search
/// matches: its name, its branch and the note on its checkout, as the
/// window's own search reads them.
fn search_rows(endpoint: &Endpoint, sessions: &Sessions, cx: &App) -> Vec<Value> {
    let notes = crate::worktree_notes::Notes::of(cx);
    let session = sessions.merged();
    workspace_entries(&session.workspaces)
        .into_iter()
        .map(|(row, child)| (&session.workspaces[row], child))
        .map(|(workspace, child)| {
            json!({
                "agent_status": status_name(workspace.status),
                "branch": workspace.branch,
                "endpoint": endpoint.id,
                "id": workspace.id,
                "label": workspace_label(workspace, child),
                "note": workspace_note(workspace, notes, &endpoint.id),
            })
        })
        .collect()
}
