//! The New Space launchpad modal: lets the user start an ACP agent chat, a Git
//! worktree, or a terminal workspace on the currently selected host or any
//! chosen host without covering the sidebar.
// i18n: migrated

use crate::{
    SheprdWindow,
    config::{corners, mix},
    controls::Command,
    direction::Logical,
    i18n::fl,
    icons::AgentIcon,
    menu::{Page, online},
    search_input::SearchInput,
    window::Flash,
};
use gpui::{prelude::*, *};
use sheprd_backend::WorktreeBackend as Backend;
use sheprd_chat_protocol::Agent;

/// The modal's target width, clamped to the viewport in `menu/chrome.rs`.
pub(super) const PANEL_WIDTH: f32 = 540.;

/// Maximum host pills shown before offering the "All N" expander pill.
const VISIBLE_HOSTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewSpaceMode {
    Chat,
    Worktree,
    Terminal,
}

impl NewSpaceMode {
    const ALL: [Self; 3] = [Self::Chat, Self::Worktree, Self::Terminal];

    fn label(self) -> String {
        match self {
            Self::Chat => fl!("new-space-mode-chat"),
            Self::Worktree => fl!("new-space-mode-worktree"),
            Self::Terminal => fl!("new-space-mode-terminal"),
        }
    }

    fn selector(self) -> &'static str {
        match self {
            Self::Chat => "new-space-mode-chat",
            Self::Worktree => "new-space-mode-worktree",
            Self::Terminal => "new-space-mode-terminal",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Chat => Self::Worktree,
            Self::Worktree => Self::Terminal,
            Self::Terminal => Self::Chat,
        }
    }
}

pub(crate) struct NewSpaceState {
    pub(crate) endpoint_id: String,
    pub(crate) opened_from_host_row: bool,
    pub(crate) mode: NewSpaceMode,
    pub(crate) agent: Option<Agent>,
    pub(crate) backend: Option<Backend>,
    pub(crate) backend_menu_open: bool,
    pub(crate) all_hosts_open: bool,
    pub(crate) search: Entity<SearchInput>,
    _subscription: Subscription,
}

/// Effective choices after applying any live filter text typed into the modal.
struct Resolved {
    endpoint_index: usize,
    mode: NewSpaceMode,
    agents: Vec<Agent>,
    agent: Option<Agent>,
    backends: Vec<Backend>,
    backend: Option<Backend>,
    matching_hosts: Vec<usize>,
}

impl SheprdWindow {
    /// Opens the centered New Space launchpad modal. When `endpoint_id` is
    /// `None` (the top-of-sidebar `+` button), the currently selected host is
    /// pre-selected; when `Some(id)` (a host header's `+`), that host is
    /// pre-selected instead.
    pub(crate) fn open_new_space_modal(
        &mut self,
        endpoint_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = (match endpoint_id {
            Some(id) => self.endpoints.iter().position(|ep| ep.id == id),
            None => {
                (self.selected_endpoint < self.endpoints.len()).then_some(self.selected_endpoint)
            }
        }) else {
            self.show_flash(Flash::warning(fl!("new-space-host-unavailable")), cx);
            return;
        };
        if !self.endpoints[index].enabled {
            self.show_flash(Flash::warning(fl!("new-space-host-unavailable")), cx);
            return;
        }
        let target_id = self.endpoints[index].id.clone();
        self.probe_chat_agents_for(&target_id, false, cx);

        let backends = self.space_backends_for(index, cx);
        let available = self.space_backend_availability(index, cx);
        let agents = if available.supports_explicit(self.kept_space_provider()) {
            self.chat_agents_at(index)
        } else {
            Vec::new()
        };
        if !self.open_menu(window, cx) {
            return;
        }

        let agent = self
            .chats
            .last_started
            .filter(|last| agents.contains(last))
            .or_else(|| agents.first().copied());
        let mode = if agent.is_some() {
            NewSpaceMode::Chat
        } else {
            NewSpaceMode::Terminal
        };
        let preferred_backend = self
            .space_backend_for(index, None, None, cx)
            .map(Backend::Terminal)
            .filter(|choice| backends.contains(choice))
            .or_else(|| backends.first().copied());

        let search = cx.new(SearchInput::new);
        let focus = search.read(cx).focus.clone();
        let subscription = cx.observe(&search, |this, _, cx| {
            this.sync_new_space_filter(cx);
            cx.notify();
        });
        let label = self.endpoints[index].label.clone();
        search.update(cx, |input, cx| {
            input.set_label(&fl!("new-space-search-label"), cx);
            input.set_placeholder(&fl!("new-space-search-placeholder", host = label), cx);
            input.set_appearance(self.config.ui.clone(), self.theme.clone(), cx);
        });

        self.menu.page = Some(Page::NewSpace);
        self.menu.new_space = Some(NewSpaceState {
            endpoint_id: target_id,
            opened_from_host_row: endpoint_id.is_some(),
            mode,
            agent,
            backend: preferred_backend,
            backend_menu_open: false,
            all_hosts_open: false,
            search,
            _subscription: subscription,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Which host endpoint the open New Space modal is targeting, if open.
    pub(crate) fn new_space_target_host(&self) -> Option<&str> {
        (self.menu.page == Some(Page::NewSpace))
            .then(|| self.menu.new_space.as_ref().map(|s| s.endpoint_id.as_str()))
            .flatten()
    }

    /// Whether the top-of-sidebar `+` button opened the currently open modal.
    pub(crate) fn new_space_top_button_open(&self) -> bool {
        self.menu.page == Some(Page::NewSpace)
            && self
                .menu
                .new_space
                .as_ref()
                .is_some_and(|state| !state.opened_from_host_row)
    }

    fn new_space_select_host(&mut self, endpoint_id: String, cx: &mut Context<Self>) {
        let Some(index) = self.endpoints.iter().position(|ep| ep.id == endpoint_id) else {
            return;
        };
        if !self.endpoints[index].enabled {
            return;
        }
        self.probe_chat_agents_for(&endpoint_id, false, cx);
        let backends = self.space_backends_for(index, cx);
        let available = self.space_backend_availability(index, cx);
        let agents = if available.supports_explicit(self.kept_space_provider()) {
            self.chat_agents_at(index)
        } else {
            Vec::new()
        };
        let preferred_backend = self
            .space_backend_for(index, None, None, cx)
            .map(Backend::Terminal)
            .filter(|choice| backends.contains(choice))
            .or_else(|| backends.first().copied());
        let label = self.endpoints[index].label.clone();

        if let Some(state) = self.menu.new_space.as_mut() {
            state.endpoint_id = endpoint_id;
            state.backend_menu_open = false;
            if !state.agent.is_some_and(|a| agents.contains(&a)) {
                state.agent = self
                    .chats
                    .last_started
                    .filter(|last| agents.contains(last))
                    .or_else(|| agents.first().copied());
            }
            if !state.backend.is_some_and(|b| backends.contains(&b)) {
                state.backend = preferred_backend;
            }
            state.search.update(cx, |input, cx| {
                input.set_placeholder(&fl!("new-space-search-placeholder", host = label), cx);
            });
        }
        cx.notify();
    }

    /// Keeps host/mode/agent/backend aligned when the user types a quick filter.
    fn sync_new_space_filter(&mut self, cx: &App) {
        let Some(state) = self.menu.new_space.as_ref() else {
            return;
        };
        let query = state.search.read(cx).text().trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        let endpoint_index = self
            .endpoints
            .iter()
            .position(|ep| ep.id == state.endpoint_id)
            .unwrap_or(self.selected_endpoint);
        let agents = self.chat_agents_at(endpoint_index);
        let backends = self.space_backends_for(endpoint_index, cx);
        let matched_agent = agents.iter().copied().find(|agent| {
            agent.display_name().to_lowercase().contains(&query)
                || agent.name().to_lowercase().contains(&query)
        });
        let matched_backend = backends.iter().copied().find(|&backend| {
            Self::space_backend_label(backend)
                .to_lowercase()
                .contains(&query)
        });
        let matched_host = self
            .endpoints
            .iter()
            .find(|ep| ep.enabled && ep.label.to_lowercase().contains(&query))
            .map(|ep| ep.id.clone());
        let matched_worktree = "worktree".contains(&query);

        if let Some(state) = self.menu.new_space.as_mut() {
            if let Some(agent) = matched_agent {
                state.mode = NewSpaceMode::Chat;
                state.agent = Some(agent);
            } else if matched_worktree {
                state.mode = NewSpaceMode::Worktree;
            } else if let Some(backend) = matched_backend {
                state.mode = NewSpaceMode::Terminal;
                state.backend = Some(backend);
            } else if let Some(host_id) = matched_host {
                state.endpoint_id = host_id;
            }
        }
    }

    fn resolve_new_space(&self, state: &NewSpaceState, cx: &App) -> Option<Resolved> {
        let endpoint_index = self
            .endpoints
            .iter()
            .position(|ep| ep.id == state.endpoint_id)
            .or_else(|| {
                (self.selected_endpoint < self.endpoints.len()).then_some(self.selected_endpoint)
            })?;
        let query = state.search.read(cx).text().trim().to_lowercase();
        let available = self.space_backend_availability(endpoint_index, cx);
        let all_agents = if available.supports_explicit(self.kept_space_provider()) {
            self.chat_agents_at(endpoint_index)
        } else {
            Vec::new()
        };
        let filtered_agents: Vec<Agent> = if query.is_empty() {
            all_agents.clone()
        } else {
            let matching: Vec<Agent> = all_agents
                .iter()
                .copied()
                .filter(|agent| {
                    agent.display_name().to_lowercase().contains(&query)
                        || agent.name().to_lowercase().contains(&query)
                })
                .collect();
            if matching.is_empty() {
                all_agents
            } else {
                matching
            }
        };
        let agent = state
            .agent
            .filter(|a| filtered_agents.contains(a))
            .or_else(|| filtered_agents.first().copied());

        let backends = self.space_backends_for(endpoint_index, cx);
        let backend = state
            .backend
            .filter(|b| backends.contains(b))
            .or_else(|| {
                self.space_backend_for(endpoint_index, None, None, cx)
                    .map(Backend::Terminal)
                    .filter(|b| backends.contains(b))
            })
            .or_else(|| backends.first().copied());

        let matching_hosts: Vec<usize> = self
            .endpoints
            .iter()
            .enumerate()
            .filter(|(_, ep)| {
                ep.enabled && (query.is_empty() || ep.label.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();
        let matching_hosts = if matching_hosts.is_empty() {
            self.endpoints
                .iter()
                .enumerate()
                .filter(|(_, ep)| ep.enabled)
                .map(|(i, _)| i)
                .collect()
        } else {
            matching_hosts
        };

        Some(Resolved {
            endpoint_index,
            mode: state.mode,
            agents: filtered_agents,
            agent,
            backends,
            backend,
            matching_hosts,
        })
    }

    pub(in crate::menu) fn new_space_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = self.menu.new_space.as_ref() else {
            return false;
        };
        let (composing, empty_query) = {
            let input = state.search.read(cx);
            (input.is_composing(), input.text().is_empty())
        };
        if composing {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                if let Some(state) = self.menu.new_space.as_mut()
                    && (state.backend_menu_open || state.all_hosts_open)
                {
                    state.backend_menu_open = false;
                    state.all_hosts_open = false;
                    cx.notify();
                    return true;
                }
                self.dismiss_menu(window, cx);
                true
            }
            "enter" if !event.is_held => {
                self.submit_new_space(window, cx);
                true
            }
            "tab" if !event.keystroke.modifiers.modified() => {
                if let Some(state) = self.menu.new_space.as_mut() {
                    state.mode = state.mode.next();
                    state.backend_menu_open = false;
                    cx.notify();
                }
                true
            }
            "left" | "right" if empty_query && !event.keystroke.modifiers.modified() => {
                let resolved = self.resolve_new_space(state, cx);
                if let Some(resolved) = resolved
                    && resolved.mode == NewSpaceMode::Chat
                    && !resolved.agents.is_empty()
                {
                    let len = resolved.agents.len();
                    let current = resolved
                        .agent
                        .and_then(|a| resolved.agents.iter().position(|x| *x == a))
                        .unwrap_or(0);
                    let next = if event.keystroke.key == "left" {
                        (current + len - 1) % len
                    } else {
                        (current + 1) % len
                    };
                    if let Some(state) = self.menu.new_space.as_mut() {
                        state.agent = Some(resolved.agents[next]);
                    }
                    cx.notify();
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub(crate) fn submit_new_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.menu.new_space.as_ref() else {
            return;
        };
        let Some(resolved) = self.resolve_new_space(state, cx) else {
            self.dismiss_menu(window, cx);
            return;
        };
        let target_id = self.endpoints[resolved.endpoint_index].id.clone();
        let mode = resolved.mode;
        let agent = resolved.agent;
        let backend = resolved.backend;

        self.dismiss_menu(window, cx);

        if self.endpoints[self.selected_endpoint].id != target_id
            && !self.select_endpoint(&target_id, cx)
        {
            self.show_flash(Flash::warning(fl!("new-space-host-unavailable")), cx);
            return;
        }

        match mode {
            NewSpaceMode::Chat => {
                let Some(agent) = agent else {
                    self.show_flash(Flash::warning(fl!("new-space-no-agents")), cx);
                    return;
                };
                self.launch_space_chat(agent, window, cx);
            }
            NewSpaceMode::Worktree => {
                self.open_new_worktree(window, cx);
            }
            NewSpaceMode::Terminal => {
                let Some(backend) = backend else {
                    self.show_flash(Flash::warning(fl!("workspace-dialog-no-backend")), cx);
                    return;
                };
                self.launch_space_backend(backend, window, cx);
            }
        }
    }

    fn host_cpu_percent(&self, index: usize) -> Option<u32> {
        let endpoint = self.endpoints.get(index)?;
        let host = crate::usage::Host::load_of(&endpoint.connection.target)?;
        let reading = self.system_load.get(&host)?;
        let cpu = reading.latest()?.cpu?;
        Some(cpu.round().clamp(0., 100.) as u32)
    }

    pub(in crate::menu) fn render_new_space(&self, cx: &mut Context<Self>) -> Div {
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
            .p(px(2.))
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.active))
            .row()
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

        let footer = div()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .border_t_1()
            .border_color(rgb(theme.active))
            .bg(rgb(footer_bg))
            .row()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(modes)
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(8.))
                    .children(backend_button)
                    .child(launch_button),
            );

        div()
            .debug_selector(|| "new-space-modal".into())
            .flex()
            .flex_col()
            .w_full()
            .child(search_row)
            .child(
                div()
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
