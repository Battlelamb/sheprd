//! Rendering for the centered New Space launchpad modal.
// i18n: migrated

use super::{NewSpaceMode, VISIBLE_HOSTS};
use crate::{
    SheprdWindow,
    config::{corners, mix},
    controls::Command,
    direction::Logical,
    i18n::fl,
    icons::AgentIcon,
    menu::online,
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    fn host_cpu_percent(&self, index: usize) -> Option<u32> {
        let endpoint = self.endpoints.get(index)?;
        let host = crate::usage::Host::load_of(&endpoint.connection.target)?;
        let reading = self.system_load.get(&host)?;
        let cpu = reading.latest()?.cpu?;
        Some(cpu.round().clamp(0., 100.) as u32)
    }

    pub(in crate::menu) fn render_new_space(
        &self,
        viewport: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(state) = self.menu.new_space.as_ref() else {
            return div();
        };
        let Some(resolved) = self.resolve_new_space(state, cx) else {
            return div();
        };
        let theme = &self.theme;
        let font = &self.config.ui;
        let primary = theme.primary();
        let active_tint = mix(theme.surface, primary, 14);
        let footer_bg = mix(theme.surface, theme.background, 45);
        let shortcut = self
            .config
            .keybindings
            .primary(Command::Workspace)
            .to_owned();
        let active_endpoint_id = self
            .endpoints
            .get(self.selected_endpoint)
            .map(|ep| ep.id.as_str())
            .unwrap_or_default();

        let search_input = state.search.clone();
        let search_focus = search_input.read(cx).focus.clone();
        let search_row = div()
            .id("new-space-search-row")
            .debug_selector(|| "new-space-search-row".into())
            .flex_none()
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .row()
            .items_center()
            .gap(px(10.))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&search_focus, cx);
            })
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if matches!(event.keystroke.key.as_str(), "left" | "right")
                    && !event.keystroke.modifiers.modified()
                    && this.cycle_new_space_agent(event.keystroke.key == "left", cx)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                }
            }))
            .child(
                svg()
                    .path("icons/search.svg")
                    .size(px(15.))
                    .flex_none()
                    .text_color(rgb(theme.muted)),
            )
            .child(div().flex_1().min_w_0().child(search_input))
            .when(!shortcut.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(corners::SMALL))
                        .bg(rgb(theme.active))
                        .text_size(px((font.size - 1.5).max(9.)))
                        .text_color(rgb(theme.muted))
                        .child(shortcut),
                )
            });

        // Section 1: Agent tiles
        let agents_section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px((font.size - 2.).max(9.5)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.muted))
                    .child(fl!("new-space-section-agents").to_uppercase()),
            )
            .map(|section| {
                if resolved.agents.is_empty() {
                    return section.child(
                        div()
                            .py(px(8.))
                            .text_size(px((font.size - 0.5).max(10.)))
                            .text_color(rgb(theme.muted))
                            .child(fl!("new-space-no-agents")),
                    );
                }
                let row = div().flex().flex_wrap().gap(px(8.)).children(
                    resolved.agents.iter().copied().map(|agent| {
                        let selected =
                            resolved.mode == NewSpaceMode::Chat && resolved.agent == Some(agent);
                        let icon_path = AgentIcon::from_identity(Some(agent.name())).path();
                        let selector = format!("new-space-agent-{agent}");
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .role(Role::Button)
                            .aria_label(agent.display_name())
                            .flex_1()
                            .min_w(px(86.))
                            .py(px(10.))
                            .px(px(6.))
                            .rounded(px(corners::CONTROL + 2.))
                            .border_1()
                            .border_color(rgb(if selected { primary } else { theme.active }))
                            .bg(rgb(if selected { active_tint } else { theme.surface }))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(|style| {
                                style.border_color(rgb(if selected {
                                    primary
                                } else {
                                    theme.muted
                                }))
                            })
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                if let Some(state) = this.menu.new_space.as_mut() {
                                    state.mode = NewSpaceMode::Chat;
                                    state.agent = Some(agent);
                                    state.backend_menu_open = false;
                                }
                                if event.click_count() >= 2 {
                                    this.submit_new_space(window, cx);
                                } else {
                                    cx.notify();
                                }
                            }))
                            .child(
                                svg()
                                    .path(icon_path)
                                    .size(px(20.))
                                    .flex_none()
                                    .text_color(rgb(theme.foreground)),
                            )
                            .child(
                                div()
                                    .text_size(px((font.size - 1.).max(10.)))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(theme.foreground))
                                    .truncate()
                                    .child(agent.display_name()),
                            )
                    }),
                );
                section.child(row)
            });

        // Section 2: Target host pills
        let mut shown_hosts = resolved.matching_hosts.clone();
        let total_hosts = shown_hosts.len();
        let show_expander = !state.all_hosts_open && total_hosts > VISIBLE_HOSTS;
        if show_expander {
            // Always keep the selected target host and the current host visible.
            let mut keep = Vec::with_capacity(VISIBLE_HOSTS);
            if shown_hosts.contains(&resolved.endpoint_index) {
                keep.push(resolved.endpoint_index);
            }
            if shown_hosts.contains(&self.selected_endpoint)
                && !keep.contains(&self.selected_endpoint)
            {
                keep.push(self.selected_endpoint);
            }
            for idx in &shown_hosts {
                if keep.len() >= VISIBLE_HOSTS {
                    break;
                }
                if !keep.contains(idx) {
                    keep.push(*idx);
                }
            }
            shown_hosts = keep;
        }

        let hosts_section = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px((font.size - 2.).max(9.5)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.muted))
                    .child(fl!("new-space-section-hosts").to_uppercase()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(shown_hosts.into_iter().map(|idx| {
                        let endpoint = &self.endpoints[idx];
                        let id = endpoint.id.clone();
                        let click_id = id.clone();
                        let selected = idx == resolved.endpoint_index;
                        let is_current = endpoint.id == active_endpoint_id;
                        let is_online = self.host_online(endpoint);
                        let cpu = self.host_cpu_percent(idx);
                        let selector = format!("new-space-host-{id}");
                        let mut text = endpoint.label.clone();
                        if let Some(pct) = cpu {
                            text.push_str(&format!(" · {pct}%"));
                        }
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .role(Role::Button)
                            .aria_label(endpoint.label.clone())
                            .px(px(10.))
                            .py(px(5.))
                            .rounded(px(corners::CONTROL))
                            .border_1()
                            .border_color(rgb(if selected { primary } else { theme.active }))
                            .bg(rgb(if selected { active_tint } else { theme.surface }))
                            .row()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .hover(|style| {
                                style.border_color(rgb(if selected {
                                    primary
                                } else {
                                    theme.muted
                                }))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.new_space_select_host(click_id.clone(), cx);
                            }))
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(
                                if is_online {
                                    online(theme)
                                } else {
                                    theme.muted
                                },
                            )))
                            .child(
                                div()
                                    .text_size(px((font.size - 0.5).max(10.)))
                                    .font_weight(if selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(rgb(if selected {
                                        primary
                                    } else {
                                        theme.foreground
                                    }))
                                    .child(text),
                            )
                            .when(is_current, |pill| {
                                pill.child(
                                    div()
                                        .text_size(px((font.size - 1.5).max(9.5)))
                                        .text_color(rgb(theme.muted))
                                        .child(fl!("new-space-host-current")),
                                )
                            })
                    }))
                    .when(show_expander, |row| {
                        row.child(
                            div()
                                .id("new-space-hosts-all")
                                .debug_selector(|| "new-space-hosts-all".into())
                                .role(Role::Button)
                                .px(px(9.))
                                .py(px(5.))
                                .rounded(px(corners::CONTROL))
                                .border_1()
                                .border_color(rgb(theme.active))
                                .bg(rgb(theme.surface))
                                .row()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .hover(|style| style.bg(rgb(theme.active)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(state) = this.menu.new_space.as_mut() {
                                        state.all_hosts_open = true;
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .text_size(px((font.size - 0.5).max(10.)))
                                        .text_color(rgb(theme.muted))
                                        .child(fl!("new-space-host-all", count = total_hosts)),
                                )
                                .child(
                                    svg()
                                        .path("icons/chevron-down.svg")
                                        .size(px(11.))
                                        .flex_none()
                                        .text_color(rgb(theme.muted)),
                                ),
                        )
                    }),
            );

        // Optional inline backend selector row when expanded
        let backend_picker =
            (state.backend_menu_open && !resolved.backends.is_empty()).then(|| {
                div()
                    .debug_selector(|| "new-space-backend-list".into())
                    .flex_none()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(rgb(theme.active))
                    .bg(rgb(footer_bg))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .children(resolved.backends.iter().copied().map(|backend| {
                        let selected = resolved.backend == Some(backend);
                        let label = Self::space_backend_label(backend);
                        let selector = format!("new-space-backend-{}", backend.name());
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .role(Role::Button)
                            .px(px(9.))
                            .py(px(4.))
                            .rounded(px(corners::SMALL))
                            .border_1()
                            .border_color(rgb(if selected { primary } else { theme.active }))
                            .bg(rgb(if selected { active_tint } else { theme.surface }))
                            .text_size(px((font.size - 0.5).max(10.)))
                            .text_color(rgb(if selected { primary } else { theme.foreground }))
                            .cursor_pointer()
                            .hover(|style| style.border_color(rgb(primary)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(state) = this.menu.new_space.as_mut() {
                                    state.backend = Some(backend);
                                    state.mode = NewSpaceMode::Terminal;
                                    state.backend_menu_open = false;
                                }
                                cx.notify();
                            }))
                            .child(label)
                    }))
            });

        // Mode segmented control
        let modes = div()
            .flex_none()
            .max_w_full()
            .p(px(2.))
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.active))
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .children(NewSpaceMode::ALL.into_iter().map(|mode| {
                let selected = resolved.mode == mode;
                let selector = mode.selector();
                div()
                    .id(selector)
                    .debug_selector(move || selector.into())
                    .role(Role::Button)
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(corners::SMALL))
                    .when(selected, |seg| seg.bg(rgb(theme.surface)).shadow_sm())
                    .text_size(px((font.size - 0.5).max(10.)))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if selected {
                        theme.foreground
                    } else {
                        theme.muted
                    }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(state) = this.menu.new_space.as_mut() {
                            state.mode = mode;
                            if mode != NewSpaceMode::Terminal {
                                state.backend_menu_open = false;
                            }
                        }
                        cx.notify();
                    }))
                    .child(mode.label())
            }));

        // Compact backend dropdown trigger + primary Launch button
        let backend_button = resolved.backend.map(|backend| {
            let label = Self::space_backend_label(backend);
            div()
                .id("new-space-backend")
                .debug_selector(|| "new-space-backend".into())
                .role(Role::Button)
                .px(px(9.))
                .py(px(5.))
                .rounded(px(corners::CONTROL))
                .border_1()
                .border_color(rgb(if state.backend_menu_open {
                    primary
                } else {
                    theme.active
                }))
                .bg(rgb(theme.surface))
                .row()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(state) = this.menu.new_space.as_mut() {
                        state.backend_menu_open = !state.backend_menu_open;
                    }
                    cx.notify();
                }))
                .child(
                    div()
                        .text_size(px((font.size - 0.5).max(10.)))
                        .text_color(rgb(theme.foreground))
                        .child(fl!("new-space-backend", backend = label.as_ref())),
                )
                .child(
                    svg()
                        .path(if state.backend_menu_open {
                            "icons/chevron-up.svg"
                        } else {
                            "icons/chevron-down.svg"
                        })
                        .size(px(11.))
                        .flex_none()
                        .text_color(rgb(theme.muted)),
                )
        });

        let can_launch = match resolved.mode {
            NewSpaceMode::Chat => resolved.agent.is_some(),
            NewSpaceMode::Worktree => true,
            NewSpaceMode::Terminal => resolved.backend.is_some(),
        };
        let launch_button = div()
            .id("new-space-launch")
            .debug_selector(|| "new-space-launch".into())
            .role(Role::Button)
            .px(px(13.))
            .py(px(5.))
            .rounded(px(corners::CONTROL))
            .bg(rgb(if can_launch {
                theme.foreground
            } else {
                theme.active
            }))
            .text_size(px((font.size - 0.5).max(10.)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if can_launch {
                theme.text_on(theme.foreground)
            } else {
                theme.muted
            }))
            .when(can_launch, |btn| {
                btn.cursor_pointer()
                    .hover(|style| style.opacity(0.88))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.submit_new_space(window, cx);
                    }))
            })
            .child(format!("{} ↵", fl!("new-space-launch")));

        let panel_width = (viewport.width - self.new_space_canvas_inset(viewport) - px(32.))
            .max(px(0.))
            .min(px(super::PANEL_WIDTH));
        let narrow_footer = panel_width < px(440.);

        let footer = div()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .border_t_1()
            .border_color(rgb(theme.active))
            .bg(rgb(footer_bg))
            .row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(modes)
            .child(
                div()
                    .max_w_full()
                    .row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(backend_button)
                    .child(launch_button),
            );

        // Reserve room for the outer modal margin, search row, footer (two rows
        // when the panel narrows), and optional backend picker so the middle
        // body scrolls instead of clipping the launch controls.
        let chrome_height = 48.
            + (font.line_height() + 32.)
            + (font.line_height() + 36.) * if narrow_footer { 2. } else { 1. }
            + if backend_picker.is_some() {
                font.line_height() + 30.
            } else {
                0.
            };
        let body_max_h = (viewport.height - px(chrome_height)).max(px(64.));

        div()
            .debug_selector(|| "new-space-modal".into())
            .flex()
            .flex_col()
            .w_full()
            .child(search_row)
            .child(
                div()
                    .id("new-space-body")
                    .debug_selector(|| "new-space-body".into())
                    .max_h(body_max_h)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(14.))
                    .child(agents_section)
                    .child(hosts_section),
            )
            .children(backend_picker)
            .child(footer)
    }
}
