//! The New Space launchpad modal: lets the user start an ACP agent chat, a Git
//! worktree, or a terminal workspace on the currently selected host or any
//! chosen host without covering the sidebar.
// i18n: migrated

mod render;
#[cfg(test)]
mod tests;

use crate::{SheprdWindow, i18n::fl, menu::Page, search_input::SearchInput, window::Flash};
use gpui::{
    App, AppContext as _, Context, Entity, KeyDownEvent, Pixels, Size, Subscription, Window, px,
};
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
pub(super) struct Resolved {
    pub(super) endpoint_index: usize,
    pub(super) mode: NewSpaceMode,
    pub(super) agents: Vec<Agent>,
    pub(super) agent: Option<Agent>,
    pub(super) backends: Vec<Backend>,
    pub(super) backend: Option<Backend>,
    pub(super) matching_hosts: Vec<usize>,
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

    /// Start-edge inset that centers `Page::NewSpace` inside the main canvas
    /// rather than over the expanded sidebar, falling back to full-window
    /// centering on unusually narrow windows.
    pub(in crate::menu) fn new_space_canvas_inset(&self, viewport: Size<Pixels>) -> Pixels {
        let sidebar = self
            .sidebar_column_width(f32::from(viewport.width))
            .unwrap_or(0.);
        if f32::from(viewport.width) - sidebar >= 300. {
            px(sidebar)
        } else {
            px(0.)
        }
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
    fn sync_new_space_filter(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.menu.new_space.as_ref() else {
            return;
        };
        let query = state.search.read(cx).text().trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        let current_endpoint_id = state.endpoint_id.clone();
        let endpoint_index = self
            .endpoints
            .iter()
            .position(|ep| ep.id == current_endpoint_id)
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

        if let Some(agent) = matched_agent {
            if let Some(state) = self.menu.new_space.as_mut() {
                state.mode = NewSpaceMode::Chat;
                state.agent = Some(agent);
            }
        } else if matched_worktree {
            if let Some(state) = self.menu.new_space.as_mut() {
                state.mode = NewSpaceMode::Worktree;
            }
        } else if let Some(backend) = matched_backend {
            if let Some(state) = self.menu.new_space.as_mut() {
                state.mode = NewSpaceMode::Terminal;
                state.backend = Some(backend);
            }
        } else if let Some(host_id) = matched_host
            && host_id != current_endpoint_id
        {
            self.new_space_select_host(host_id, cx);
        }
    }

    pub(super) fn resolve_new_space(&self, state: &NewSpaceState, cx: &App) -> Option<Resolved> {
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

    pub(super) fn cycle_new_space_agent(&mut self, left: bool, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.menu.new_space.as_ref() else {
            return false;
        };
        let (composing, empty_query) = {
            let input = state.search.read(cx);
            (input.is_composing(), input.text().is_empty())
        };
        if composing || !empty_query {
            return false;
        }
        let Some(resolved) = self.resolve_new_space(state, cx) else {
            return false;
        };
        if resolved.mode != NewSpaceMode::Chat || resolved.agents.is_empty() {
            return false;
        }
        let len = resolved.agents.len();
        let current = resolved
            .agent
            .and_then(|a| resolved.agents.iter().position(|x| *x == a))
            .unwrap_or(0);
        let next = if left {
            (current + len - 1) % len
        } else {
            (current + 1) % len
        };
        if let Some(state) = self.menu.new_space.as_mut() {
            state.agent = Some(resolved.agents[next]);
        }
        cx.notify();
        true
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
        if state.search.read(cx).is_composing() {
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
            "left" | "right" if !event.keystroke.modifiers.modified() => {
                self.cycle_new_space_agent(event.keystroke.key == "left", cx)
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
}
