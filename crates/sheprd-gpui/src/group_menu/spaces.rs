//! Shared space-creation helpers used by the New Space launchpad modal and
//! CLI/shortcut commands.
use super::{Action, Backend, Target};
use crate::{
    SheprdWindow, browser,
    core_terminals::{Host, Purpose},
    i18n::{Localize, fl},
    window::Flash,
};
use gpui::{App, Context, Window};
use sheprd_backend::{Spawn, TerminalBackend};

impl SheprdWindow {
    pub(super) fn menu_actions_for(&self, target: Target, cx: &App) -> Vec<Action> {
        match target {
            Target::Tabs(group) => self.group_actions(group, cx),
        }
    }

    pub(crate) fn space_backends_for(&self, index: usize, cx: &App) -> Vec<Backend> {
        let Some(endpoint) = self.endpoints.get(index) else {
            return Vec::new();
        };
        let available = self.space_backend_availability(index, cx);
        let mut backends = Vec::new();
        for backend in [
            Backend::HERDR,
            Backend::CORE,
            Backend::SHEPRD,
            Backend::T3,
            Backend::TMUX,
        ] {
            let offered = match backend {
                Backend::HERDR => available.herdr && endpoint.surface_requested(),
                Backend::Terminal(provider) => available.supports_explicit(provider),
                Backend::T3 => {
                    self.config.features.acp_chats
                        && available.supports_explicit(self.kept_space_provider())
                }
            };
            if offered {
                backends.push(backend);
            }
        }
        backends
    }

    pub(crate) fn space_backend_label(backend: Backend) -> gpui::SharedString {
        Action::Space(backend).label()
    }

    pub(crate) fn launch_space_backend(
        &mut self,
        backend: Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_space(Action::Space(backend), window, cx);
    }

    pub(crate) fn launch_space_chat(
        &mut self,
        agent: sheprd_chat_protocol::Agent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_space(Action::Chat(agent), window, cx);
    }

    pub(crate) fn new_space_on(
        &mut self,
        backend: TerminalBackend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create_space(Action::Space(Backend::Terminal(backend)), window, cx);
    }

    fn create_space(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if action == Action::Space(Backend::HERDR) {
            self.new_herdr_space(window, cx);
            return;
        }
        let scope = browser::scope(&self.endpoints[self.selected_endpoint]);
        let host = Host::of(&scope);
        let provider = match action {
            Action::Space(Backend::Terminal(provider)) => provider,
            _ => self.kept_space_provider(),
        };
        if !self
            .space_backend_availability(self.selected_endpoint, cx)
            .supports_explicit(provider)
        {
            self.show_flash(Flash::warning(fl!("workspace-dialog-no-backend")), cx);
            return;
        }
        // Prepare before making the space. A missing helper leaves the current
        // workspace intact and the error visible there.
        let program = match action {
            Action::Space(Backend::T3) => self.t3_worktree_spawn(&host),
            Action::Space(_) => Ok(Spawn::default()),
            Action::Chat(agent) => self.prepare_core_chat(agent, &host, None),
            _ => return,
        };
        let mut spawn = match program {
            Ok(spawn) => spawn,
            Err(error) => {
                self.show_flash(
                    Flash::warning(fl!("chat-start-failed", error = error.localize())),
                    cx,
                );
                return;
            }
        };
        spawn.cwd = self.front_workspace_cwd();
        let Some(workspace) = self.keep_workspace_in(&scope, None, spawn.cwd.as_deref(), cx) else {
            return;
        };
        let purpose = Purpose::Tab {
            focus: true,
            group: None,
            scope: scope.clone(),
            workspace: workspace.clone(),
        };
        // Use the same cleanup as CLI creation if the first tab fails asynchronously.
        if self
            .start_space_program(purpose, spawn, provider, cx)
            .is_none()
        {
            self.forget_empty_kept_workspace(&scope, &workspace, window, cx);
            self.show_flash(Flash::warning(fl!("workspace-dialog-no-backend")), cx);
            return;
        }
        self.focus_kept_workspace(&workspace, cx);
        self.record_space_backend(provider, cx);
        if let Action::Chat(agent) = action {
            self.chats.last_started = Some(agent);
            self.show_flash(
                Flash::hint(fl!("chat-home-starting", agent = agent.display_name())),
                cx,
            );
        }
    }

    fn new_herdr_space(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::controls::{self, Command};
        if self.kept_in_front().is_none() && self.open_name_prompt(Command::Workspace, window, cx) {
            return;
        }
        if self.activation_deadline.is_some()
            || !self.endpoints[self.selected_endpoint].surface_requested()
        {
            self.show_flash(Flash::warning(fl!("overview-not-connected")), cx);
            return;
        }
        let request = if self.kept_in_front().is_some() {
            // The daemon's focused workspace may be an unrelated project.
            let mut params = serde_json::json!({"focus": true, "trust_repository": false});
            if let Some(cwd) = self.front_workspace_cwd() {
                params["cwd"] = serde_json::json!(cwd);
            }
            Some((sheprd_client::Method::WorkspaceCreate, params))
        } else {
            self.live
                .snapshot
                .as_deref()
                .and_then(|snapshot| controls::request(Command::Workspace, snapshot))
        };
        if let Some((method, params)) = request
            && self.request_focus_change(method.as_str(), None, |handle, boot| {
                handle.request(boot, method, params)
            })
        {
            self.discard_composition(cx);
            self.leave_kept_workspace();
            self.record_space_backend(TerminalBackend::Herdr, cx);
            window.focus(&self.focus, cx);
        } else {
            self.show_flash(Flash::warning(fl!("pr-menu-workspace-changed")), cx);
        }
        cx.notify();
    }
}
