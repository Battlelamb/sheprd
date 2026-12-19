//! The sidebar's New menu shares the tab menu's popover and keyboard handling.
use super::{Action, Backend, GroupMenu, Target};
use crate::{
    SheprdWindow, browser,
    core_terminals::{Host, Purpose},
    i18n::{Localize, fl},
    window::Flash,
};
use gpui::{App, Context, Pixels, Point, ScrollHandle, Window};
use sheprd_backend::{Spawn, TerminalBackend};

impl SheprdWindow {
    pub(crate) fn open_space_menu(
        &mut self,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.space_actions(cx).is_empty() {
            self.show_flash(Flash::warning(fl!("workspace-dialog-no-backend")), cx);
            return;
        }
        if self.open_menu(window, cx) {
            self.menu.anchor = anchor;
            self.menu.page = Some(crate::menu::Page::Group);
            self.menu.group = Some(GroupMenu {
                target: Target::NewSpace,
                selected: None,
                scroll: ScrollHandle::new(),
            });
        }
    }

    pub(super) fn menu_actions_for(&self, target: Target, cx: &App) -> Vec<Action> {
        match target {
            Target::Tabs(group) => self.group_actions(group, cx),
            Target::NewSpace => self.space_actions(cx),
        }
    }

    fn space_actions(&self, cx: &App) -> Vec<Action> {
        let available = self.space_backend_availability(self.selected_endpoint, cx);
        let mut actions = Vec::new();
        for backend in [
            Backend::HERDR,
            Backend::CORE,
            Backend::SHEPRD,
            Backend::T3,
            Backend::TMUX,
        ] {
            let offered = match backend {
                Backend::HERDR => {
                    available.herdr && self.endpoints[self.selected_endpoint].surface_requested()
                }
                Backend::Terminal(provider) => available.supports_explicit(provider),
                Backend::T3 => {
                    self.config.features.acp_chats
                        && available.supports_explicit(self.kept_space_provider())
                }
            };
            if offered {
                actions.push(Action::Space(backend));
            }
        }
        if available.supports_explicit(self.kept_space_provider()) {
            actions.extend(self.chat_agents().into_iter().map(Action::Chat));
        }
        actions
    }

    pub(super) fn activate_space_menu(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.menu_target_current() && self.space_actions(cx).contains(&action);
        self.dismiss_menu(window, cx);
        if !current {
            self.show_flash(Flash::warning(fl!("pr-menu-workspace-changed")), cx);
            return;
        }
        self.create_space(action, window, cx);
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
