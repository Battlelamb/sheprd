//! Launch from the right-clicked checkout, never from whichever tab has focus.
use super::{Label, SheprdWindow, WorkspaceMenuAction};
use crate::{
    i18n::{Localize, fl},
    window::Flash,
};
use gpui::{Context, Window};
use sheprd_session::Keeper;
use std::{path::PathBuf, time::SystemTime};

impl SheprdWindow {
    pub(super) fn add_workspace_launchers(&self, items: &mut Vec<(WorkspaceMenuAction, Label)>) {
        // Grouping is no launcher, but closes both menus' lists the same way.
        if self.menu.space_groupable {
            items.push((WorkspaceMenuAction::MoveToGroup, Label::MOVE_TO_GROUP));
        }
        if self
            .menu
            .target
            .as_ref()
            .is_none_or(|target| target.worktree.is_none())
        {
            return;
        }
        if !self.chat_agents().is_empty() {
            items.push((WorkspaceMenuAction::NewChat, Label::NEW_CHAT));
        }
        if self.local_menu_folder().is_some() {
            items.push((WorkspaceMenuAction::RevealFolder, Label::REVEAL_FOLDER));
        }
    }

    fn local_menu_folder(&self) -> Option<PathBuf> {
        if !self.menu_target_current() || self.selected_endpoint != 0 || self.selected_is_remote() {
            return None;
        }
        let folder = match self.menu.target.as_ref()?.keeper {
            Keeper::App => self.kept_pr_workspace()?.cwd,
            Keeper::Herdr1 if self.live.local_daemon_peer && self.live.status.is_connected() => {
                self.menu_target_workspace()?.new_workspace_cwd.clone()
            }
            Keeper::Herdr1 => return None,
        };
        let path = PathBuf::from(folder);
        path.is_absolute().then_some(path)
    }

    pub(super) fn reveal_workspace_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.local_menu_folder();
        self.dismiss_menu(window, cx);
        if let Some(path) = path {
            cx.reveal_path(&path);
        } else {
            self.show_flash(Flash::warning(fl!("pr-menu-workspace-changed")), cx);
        }
    }

    pub(super) fn launch_workspace_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.suggested_chat_agent(&self.chat_agents(), SystemTime::now());
        let Some(pick) = agent else {
            self.dismiss_menu(window, cx);
            self.show_flash(
                Flash::warning(fl!(
                    "fan-out-no-agents",
                    host = self.endpoints[self.selected_endpoint].label.as_str()
                )),
                cx,
            );
            return;
        };
        let agent = pick.chosen;
        let target = self
            .menu
            .target
            .as_ref()
            .filter(|_| self.menu_target_current());
        let result = match target.map(|target| target.keeper) {
            Some(Keeper::App) => self.kept_pr_workspace().map(|workspace| {
                let endpoint = &self.endpoints[self.selected_endpoint];
                let host = endpoint.id.clone();
                let connection = endpoint.connection.target.clone();
                self.start_chat_in_existing_workspace_with_settings(
                    &host,
                    &connection,
                    &workspace.id,
                    agent,
                    None,
                    true,
                    cx,
                )
                .map(|opened| opened.is_some())
            }),
            Some(Keeper::Herdr1) => {
                let workspace = self
                    .menu_target_workspace()
                    .map(|row| (row.workspace_id.clone(), row.new_workspace_cwd.clone()));
                workspace.map(|(id, cwd)| self.start_checkout_chat(agent, &id, &cwd).map(|()| true))
            }
            None => None,
        };
        self.dismiss_menu(window, cx);
        match result {
            Some(Ok(true)) => self.show_flash(
                Flash::hint(fl!("chat-home-starting", agent = agent.display_name())),
                cx,
            ),
            Some(Err(error)) => self.show_flash(
                Flash::warning(fl!("chat-start-failed", error = error.localize())),
                cx,
            ),
            _ => self.show_flash(Flash::warning(fl!("pr-menu-workspace-changed")), cx),
        }
    }
}

impl SheprdWindow {
    /// Opens the orchestrator over the workspace menu's checkout.
    pub(super) fn open_menu_orchestrator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = &self.menu.target {
            let workspace = target.id.clone();
            let folder = self.workspace_folder(&workspace);
            self.open_orchestrator_in(workspace, folder, window, cx);
        }
    }
}
