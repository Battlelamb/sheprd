//! Unified cross-host, cross-backend workspace tree for the classic sidebar
//! when `[sidebar] merge_hosts` is `Merged` or `HideHost` and more than one
//! host is configured.
//!
//! Groups all visible hosts' workspaces (Herdr 1, Herdr 2, tmux) under unique
//! projects matched by normalized git remote (or repo name fallback).

mod plan;

use self::plan::MergedPlan;
use super::{
    super::{
        agents::Indicators,
        cell::{Cell, RowContext, RowData, WorkspaceRow},
        layout::SidebarLook,
        line_height,
        merged_hosts::MergedProjectMeta,
        repository,
        row::{RowBadge, RowIcon, RowTree, shared_mark::SharedMark},
        scaled,
        workspaces::{workspace_badge_with_saved_pr, workspace_label, workspace_note},
    },
    *,
};
use crate::{config::corners, session_model::Sessions};
use std::collections::{HashMap, HashSet};

/// Prepared inputs for rendering the merged project tree.
pub(super) struct MergedRenderArgs<'a> {
    pub(super) indicators: Indicators,
    pub(super) width: f32,
    pub(super) look: SidebarLook,
    pub(super) rows: &'static dyn super::super::cell::RowLayout,
    pub(super) menu_target: Option<&'a str>,
    pub(super) nested_agents: bool,
}

impl SheprdWindow {
    /// Quick header toggle cycling between by-host, merged with host sub-groups,
    /// and merged with host headings hidden.
    pub(in crate::sidebar) fn merge_hosts_button(
        &self,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !self.config.features.moonframe_layouts
            || self.endpoints.len() <= 1
            || !self.config.layout.mode.lists_workspaces()
        {
            return None;
        }
        let mode = self.config.sidebar_style.merge_hosts;
        let merged = mode.is_merged();
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let height = line_height(font) + 2. * look.density.header_padding();
        let pill_h = scaled(font, 18.).min(height - 4.);
        let (label, hint) = match mode {
            crate::config::MergeHosts::ByHost => (
                fl!("sidebar-merge-hosts-by-host"),
                fl!("sidebar-merge-hosts-by-host-hint"),
            ),
            crate::config::MergeHosts::Merged => (
                fl!("sidebar-merge-hosts-merged"),
                fl!("sidebar-merge-hosts-merged-hint"),
            ),
            crate::config::MergeHosts::HideHost => (
                fl!("sidebar-merge-hosts-hide-host"),
                fl!("sidebar-merge-hosts-hide-host-hint"),
            ),
        };
        let hint: SharedString = hint.into();
        let (foreground, surface) = (theme.foreground, theme.surface);
        let button = div()
            .id("sidebar-merge-hosts")
            .debug_selector(|| "sidebar-merge-hosts".into());
        Some(
            self.sidebar_button(button, &label)
                .flex_none()
                .h(px(pill_h))
                .px(px(6.))
                .me(px(if merged { look.content_x().max(4.) } else { 4. }))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .text_size(px((font.size * 0.82).max(10.)))
                .text_color(rgb(if merged { theme.primary() } else { theme.muted }))
                .bg(rgb(if merged {
                    crate::config::mix(theme.sidebar_background(), theme.primary(), 16)
                } else {
                    theme.sidebar_background()
                }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::usage::Hint {
                        text: hint.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_merge_hosts(cx);
                }))
                .child(label),
        )
    }

    /// Renders all visible endpoints' workspaces merged under unique project headers.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_merged_spaces(
        &self,
        mut spaces: Stateful<Div>,
        args: MergedRenderArgs<'_>,
        highlighted: &mut Option<usize>,
        nested_focus: &mut Option<SharedString>,
        sliding: &mut bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let font = &self.config.sidebar;
        let theme = &self.theme;
        let layout = args.look.density;
        let content_x = args.look.content_x();
        let repository_gap = repository::gap(&self.config);
        let worktree_glyph = self.config.worktrees.glyph(theme);
        let host_mark = self.sidebar_host_marks();
        let kept_front = self.kept_in_front();

        let plan = MergedPlan::build(self, cx);
        let host_extras: Vec<(HashMap<String, usize>, HashSet<String>)> = plan
            .hosts
            .iter()
            .map(|host| {
                let monitored: HashMap<String, usize> = self
                    .monitored_workspaces(host.index, &host.sessions)
                    .into_iter()
                    .map(|(workspace_id, count)| (workspace_id.to_owned(), count))
                    .collect();
                let live = if host.selected {
                    &self.live
                } else {
                    &host.endpoint.live
                };
                let silenced = live
                    .snapshot
                    .as_deref()
                    .map(|snap| {
                        let mutes =
                            crate::notification_mutes::Mutes::silenced_in(cx, host.endpoint, snap);
                        snap.workspaces
                            .iter()
                            .filter(|ws| mutes.workspace(&ws.workspace_id))
                            .map(|ws| ws.workspace_id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                (monitored, silenced)
            })
            .collect();
        let hide_host = plan.hide_host;

        let mut space_rows = 0usize;
        for (proj_pos, project) in plan.projects.iter().enumerate() {
            let project_id = &project.project_id;
            let first_idx = project.first_idx;
            let indices = &project.indices;
            let first_meta = &plan.resolved[first_idx];
            let show_header = project.show_header;
            let fold_key = &project.fold_key;
            let is_folded = project.folded;
            let multi_host = project.multi_host;

            if show_header {
                let first_ref = &plan.flat_refs[first_idx];
                let first_host = &plan.hosts[first_ref.host_pos];
                let first_ws = &first_host.session.workspaces[first_ref.ws_index];
                let avatar_image = self
                    .avatars
                    .as_ref()
                    .zip(Checkout::of(
                        first_host.index == 0,
                        &first_host.endpoint.connection.target,
                        first_ws,
                    ))
                    .and_then(|(avatars, checkout)| avatars.image(checkout));
                let tile = repository::Tile::new(&first_meta.project_name, theme);
                let icon_size = scaled(font, 15.);
                let header_key = fold_key.clone();
                let chevron_key = fold_key.clone();
                let pick_proj_id = project_id.clone();
                let pick_proj_name = first_meta.project_name.clone();
                let proj_selected = self.sidebar_link.is_project_picked(None, project_id);
                let count_label = if hide_host {
                    format!("{}", indices.len())
                } else if multi_host {
                    format!("{} · {}h", indices.len(), first_meta.host_count)
                } else if first_host.endpoint.id != crate::endpoint::LOCAL {
                    format!("{} · {}", first_host.endpoint.label, indices.len())
                } else {
                    format!("{}", indices.len())
                };
                let proj_header = div()
                    .id(SharedString::from(format!("merged-project-{project_id}")))
                    .debug_selector(|| format!("merged-project-{project_id}"))
                    .flex_none()
                    .w_full()
                    .when(proj_pos > 0 && repository_gap > 0., |row| {
                        row.mt(px(repository_gap))
                    })
                    .px(px(content_x))
                    .py(px(layout.row_padding.max(2.)))
                    .row()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(proj_selected, |row| row.bg(rgb(theme.active)))
                    .hover(|style| style.bg(rgb(theme.active)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.sidebar_link.three_pane {
                            this.record_sidebar_project_pick(
                                None,
                                pick_proj_id.clone(),
                                pick_proj_name.clone(),
                            );
                            cx.notify();
                        } else {
                            this.toggle_repository(crate::endpoint::LOCAL, &header_key, cx);
                        }
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!("merged-fold-{project_id}")))
                            .flex_none()
                            .w(px(scaled(font, 12.)))
                            .text_size(px((font.size * 0.8).max(9.)))
                            .text_color(rgb(theme.muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_repository(crate::endpoint::LOCAL, &chevron_key, cx);
                            }))
                            .child(if is_folded {
                                crate::direction::glyph("\u{25b8}")
                            } else {
                                "\u{25be}"
                            }),
                    )
                    .when(self.config.show_repository_icons, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .size(px(icon_size))
                                .rounded(px(icon_size / 4.))
                                .overflow_hidden()
                                .child(
                                    RowIcon::Repository {
                                        image: avatar_image,
                                        tile,
                                    }
                                    .element(icon_size),
                                ),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.foreground))
                            .child(first_meta.project_name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px((font.size * 0.82).max(10.)))
                            .text_color(rgb(theme.muted))
                            .child(count_label),
                    );
                spaces = spaces.child(proj_header);
                space_rows += 1;
                if is_folded {
                    continue;
                }
            }

            let has_subgroups = project.batches.iter().any(|batch| batch.subgroup.is_some());
            let sub_nest = if has_subgroups {
                (layout.child_indent() * 0.5).round()
            } else {
                0.
            };

            for batch in &project.batches {
                if let Some(sub) = &batch.subgroup {
                    let group = &sub.group;
                    let sub_folded = sub.folded;
                    let sub_host = &plan.hosts[group.host_pos];
                    let sub_endpoint = sub_host.endpoint;
                    let sub_mark = host_mark(sub_endpoint, sub_host.selected);
                    let sub_selector = format!("merged-subgroup-{project_id}-{}", group.id);
                    let sub_wash_key = format!("merged-sub-wash-{project_id}-{}", group.id);
                    let toggle_key = sub.fold_key.clone();
                    let menu_endpoint = sub_endpoint.id.clone();
                    let sub_icon = (multi_host
                        && self.config.show_device_icons
                        && self.config.layout.mode.device_icons())
                    .then(|| crate::endpoint::origin::Origin::of(&sub_endpoint.connection.target));
                    let sub_font_size = (font.size * 0.82).max(9.5);
                    let sub_line_h = (line_height(font) * 0.9).max(14.);
                    let sub_icon_size = (font.size * 0.78).round();
                    let sub_row = div()
                        .id(SharedString::from(sub_selector.clone()))
                        .debug_selector(move || sub_selector.clone())
                        .relative()
                        .flex_none()
                        .w_full()
                        .ps(px(content_x + sub_nest))
                        .pe(px(content_x))
                        .py(px(layout.row_padding.min(2.)))
                        .row()
                        .items_center()
                        .gap(px(4.))
                        .text_size(px(sub_font_size))
                        .line_height(px(sub_line_h))
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.active)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_repository(crate::endpoint::LOCAL, &toggle_key, cx);
                        }))
                        .when(multi_host, |row| {
                            row.on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.open_host_menu(&menu_endpoint, event.position, window, cx);
                                    this.menu.opening_right_click =
                                        this.menu.page == Some(crate::menu::Page::Host);
                                }),
                            )
                        });
                    let sub_row = if multi_host {
                        sub_mark.apply(sub_row, &sub_wash_key, &args.look)
                    } else {
                        sub_row
                    };
                    let sub_row = sub_row
                        .child(
                            div()
                                .flex_none()
                                .w(px(scaled(font, 10.)))
                                .text_size(px((font.size * 0.75).max(8.5)))
                                .child(if sub_folded {
                                    crate::direction::glyph("\u{25b8}")
                                } else {
                                    "\u{25be}"
                                }),
                        )
                        .when_some(sub_icon, |row, origin| {
                            row.child(
                                svg()
                                    .path(origin.icon())
                                    .size(px(sub_icon_size))
                                    .flex_none()
                                    .text_color(rgb(theme.muted)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .truncate()
                                .child(group.label.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px((font.size * 0.78).max(9.)))
                                .child(format!("{}", group.indices.len())),
                        );
                    spaces = spaces.child(sub_row);
                    space_rows += 1;
                    if sub_folded {
                        continue;
                    }
                }

                let count = batch.indices.len();
                for (pos_in_group, &flat_idx) in batch.indices.iter().enumerate() {
                    let item = &plan.flat_refs[flat_idx];
                    let host = &plan.hosts[item.host_pos];
                    let (monitored, silenced) = &host_extras[item.host_pos];
                    let meta: &MergedProjectMeta = &plan.resolved[flat_idx];
                    let endpoint = host.endpoint;
                    let endpoint_id = endpoint.id.clone();
                    let workspace = &host.session.workspaces[item.ws_index];
                    let selected = host.selected;
                    let focused = selected
                        && Sessions::front_of(workspace.keeper, &host.session, kept_front)
                            == Some(workspace.id.as_str());
                    let revealed = self
                        .sidebar_link
                        .hovered
                        .as_ref()
                        .is_some_and(|(ep, ws)| ep == &endpoint_id && ws == &workspace.id);
                    if revealed || (focused && self.sidebar_link.hovered.is_none()) {
                        *highlighted = Some(space_rows);
                    }
                    space_rows += 1;

                    let mark = host_mark(endpoint, selected);
                    let activity = self.device_activity(
                        host.index,
                        endpoint,
                        selected,
                        &host.session,
                        kept_front,
                        cx,
                    );
                    let pr_view = self.endpoint_pr_view(host.index);
                    let closed_record = self.closed_project(&endpoint_id, &workspace.id, cx);
                    let closed_project = closed_record.is_some();
                    let saved_pr = closed_record.as_ref().and_then(|p| p.pr.as_ref());
                    let muted = silenced.contains(&workspace.id);
                    let picked = self.space_selection.contains(&endpoint_id, &workspace.id);
                    let note = workspace_note(
                        workspace,
                        crate::worktree_notes::Notes::of(cx),
                        &endpoint_id,
                    );
                    let indented = show_header;
                    let tree = if !show_header {
                        RowTree::None
                    } else if pos_in_group + 1 == count {
                        RowTree::LastChild
                    } else {
                        RowTree::Child
                    };
                    let linked = crate::worktree_identity::is_linked(workspace);
                    let label = workspace_label(workspace, show_header || item.child);
                    // Host identity is already conveyed by the sub-header (or the
                    // single-remote project header), and omitted in HideHost mode,
                    // so only standalone remote rows in Merged mode carry an inline
                    // host suffix on the same line.
                    let standalone_host = if project.inline_backend {
                        Some(meta.backend.short_label())
                    } else {
                        (!show_header && !hide_host && meta.show_host)
                            .then_some(endpoint.label.as_str())
                    };
                    let row_cx = RowContext {
                        indicators: args.indicators,
                        font,
                        theme,
                        look: args.look,
                        width: args.width,
                        nest: sub_nest,
                        mark,
                        host: standalone_host,
                    };

                    let id = workspace.id.clone();
                    let navigate_endpoint = endpoint_id.clone();
                    let context_endpoint = endpoint_id.clone();
                    let context_id = id.clone();

                    let pick_project = meta.project_id.clone();
                    let pick_label = label.to_owned();
                    let pick_is_project = !show_header && !linked;
                    let removing_row = self.workspace_removing(
                        host.index,
                        workspace,
                        selected.then_some(self.live.snapshot.as_deref()).flatten(),
                    );
                    let ws_selector = format!("merged-ws-{endpoint_id}-{id}");
                    let mut element = Cell::new(
                        args.rows,
                        RowData::Workspace(Box::new(WorkspaceRow {
                            workspace,
                            label,
                            inline_host: standalone_host,
                            tree,
                            repository: (!show_header && self.config.show_repository_icons)
                                .then(|| repository::name(workspace))
                                .flatten(),
                            icon: if show_header {
                                RowIcon::None
                            } else if let Some(glyph) = worktree_glyph.filter(|_| linked) {
                                RowIcon::Worktree(glyph)
                            } else if !self.config.show_repository_icons {
                                RowIcon::None
                            } else if workspace.branch.is_none() {
                                RowIcon::Blank
                            } else {
                                let image = self
                                    .avatars
                                    .as_ref()
                                    .zip(Checkout::of(
                                        host.index == 0,
                                        &endpoint.connection.target,
                                        workspace,
                                    ))
                                    .and_then(|(avatars, checkout)| avatars.image(checkout));
                                let name = repository::name(workspace).unwrap_or(label);
                                RowIcon::repository(name, image, theme)
                            },
                            fold: None,
                            grouped: show_header,
                            badge: RowBadge::with_shared(
                                workspace_badge_with_saved_pr(
                                    workspace,
                                    pr_view.as_ref().map(|view| (&self.menu.pr_cache, view)),
                                    saved_pr,
                                    (
                                        (host.index == 0).then_some(&self.git),
                                        self.config.sidebar_style.change_counts,
                                    ),
                                    (&self.teleport_marks, &endpoint.id),
                                    (note, muted),
                                    theme,
                                ),
                                SharedMark::of(&host.sharing, 0, item.ws_index),
                            ),
                            removing: removing_row,
                            closed: closed_project,
                            dormant: activity.dormant(
                                workspace,
                                closed_project,
                                focused,
                                workspace.status,
                            ),
                            status: workspace.status,
                            progress: super::super::progress::of(cx, &endpoint_id, &id),
                            monitors: super::super::monitors::shown(
                                monitored.get(id.as_str()).copied().unwrap_or(0),
                                workspace.status,
                                removing_row,
                                closed_project,
                            ),
                            lines: Vec::new(),
                        })),
                        &row_cx.marked(host.sessions.marks.get(&id).copied(), false),
                    )
                    .selected(focused)
                    .highlighted(
                        revealed || picked || (selected && args.menu_target == Some(id.as_str())),
                    )
                    .row()
                    .id(SharedString::from(ws_selector.clone()))
                    .debug_selector(move || ws_selector.clone())
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if closed_project {
                                this.open_closed_project_menu(
                                    &context_endpoint,
                                    &context_id,
                                    event.position,
                                    window,
                                    cx,
                                );
                                return;
                            }
                            if this.navigate_endpoint(
                                &context_endpoint,
                                NavigationTarget::Workspace(&context_id),
                                cx,
                            ) {
                                this.open_workspace_menu(&context_id, event.position, window, cx);
                                this.menu.opening_right_click =
                                    this.menu.page == Some(crate::menu::Page::Workspace);
                            }
                        }),
                    )
                    .on_click(cx.listener(
                        move |this, event: &ClickEvent, window, cx| {
                            if this.pick_space(&navigate_endpoint, &id, &event.modifiers(), cx) {
                                return;
                            }
                            let selected = this.activate_sidebar_workspace(
                                &navigate_endpoint,
                                &id,
                                window,
                                cx,
                            );
                            this.record_sidebar_workspace_pick(
                                &navigate_endpoint,
                                &id,
                                pick_is_project,
                                pick_project.clone(),
                                pick_label.clone(),
                            );
                            cx.notify();
                            window.focus(&this.focus, cx);
                            if selected && !closed_project && event.click_count() == 2 {
                                this.open_workspace_dialog_for(
                                    &id,
                                    crate::menu::WorkspaceAction::Rename,
                                    event.position(),
                                    window,
                                    cx,
                                );
                            }
                        },
                    ));

                    if !show_header && proj_pos > 0 && repository_gap > 0. {
                        element = element.mt(px(repository_gap));
                    }
                    spaces = spaces.child(element);

                    if args.nested_agents {
                        let indent = layout.child_indent() * if indented { 2. } else { 1. };
                        let (agent_rows, ag_focused, tab_sliding) = self.nested_agent_rows(
                            host.index,
                            &workspace.id,
                            (&row_cx, indent),
                            cx,
                        );
                        *sliding |= tab_sliding;
                        *nested_focus = nested_focus.take().or(ag_focused);
                        for ag_row in agent_rows {
                            spaces = spaces.child(ag_row);
                            space_rows += 1;
                        }
                    }
                }
            }
        }
        let _ = window;
        spaces
    }
}

#[cfg(test)]
mod tests;
