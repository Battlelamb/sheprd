//! What the delete dialog shows while Herdr removes a checkout. Herdr runs
//! Git off its event loop but answers `worktree.remove` only once Git is
//! done, and the connection sends one API request at a time, so focus and tab
//! changes wait behind a slow removal. A sliding bar and the time waited say
//! the app is not stuck. Git reports no progress, so the bar has no fraction.

use crate::{
    SheprdWindow,
    browser::Scope,
    i18n::fl,
    menu::{KeptRemoval, Removal, WorkspaceTarget},
    progress::{Progress, bar},
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::ClientShellSnapshot;
use std::time::{Duration, Instant};

impl SheprdWindow {
    pub(in crate::menu) fn render_removal_progress(&self, elapsed: Duration) -> Div {
        let theme = &self.theme;
        let seconds = elapsed.as_secs();
        div()
            .debug_selector(|| "dialog-removing".into())
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(fl!("workspace-dialog-removing"))
                    .child(
                        div()
                            .debug_selector(|| "dialog-removing-elapsed".into())
                            .text_color(rgb(theme.subtext()))
                            .child(fl!("workspace-dialog-removing-elapsed", seconds = seconds)),
                    ),
            )
            .child(bar(
                "dialog-removing-progress",
                Progress::Busy,
                crate::menu::accent(theme).into(),
                rgb(theme.active).into(),
            ))
            .child(
                div()
                    .text_color(rgb(theme.subtext()))
                    .child(fl!("workspace-dialog-removing-note")),
            )
    }

    /// How long `target`'s pending worktree removal has been running, if one is
    /// already in flight (Herdr 1 or app-kept).
    pub(in crate::menu) fn removal_elapsed(&self, target: &WorkspaceTarget) -> Option<Duration> {
        if target.keeper == sheprd_session::Keeper::App {
            if !self.menu_target_current() {
                return None;
            }
            let scope = crate::browser::scope(&self.endpoints[self.selected_endpoint]);
            return self
                .kept_removals
                .iter()
                .find(|removal| removal.pending_for(&scope, &target.id))
                .map(KeptRemoval::elapsed);
        }
        self.removal
            .as_ref()
            .filter(|removal| {
                removal.pending_for(self.menu.endpoint_target, &target.boot_id, &target.id)
            })
            .map(Removal::elapsed)
    }

    /// Whether `workspace` on `endpoint_index` has a worktree removal in flight.
    pub(crate) fn workspace_removing(
        &self,
        endpoint_index: usize,
        workspace: &sheprd_session::Workspace,
        snapshot: Option<&ClientShellSnapshot>,
    ) -> bool {
        let Some(endpoint) = self.endpoints.get(endpoint_index) else {
            return false;
        };
        if workspace.keeper == sheprd_session::Keeper::App {
            return self.kept_removal_pending(&crate::browser::scope(endpoint), &workspace.id);
        }
        endpoint_index == self.selected_endpoint
            && self.live.status.is_connected()
            && snapshot.is_some_and(|snapshot| {
                self.removal.as_ref().is_some_and(|removal| {
                    removal.pending_for(
                        (self.selection_epoch, endpoint.generation),
                        &snapshot.boot_id,
                        &workspace.id,
                    )
                })
            })
    }

    pub(in crate::menu) fn kept_removal_pending(&self, scope: &Scope, workspace: &str) -> bool {
        self.kept_removals
            .iter()
            .any(|removal| removal.pending_for(scope, workspace))
    }

    pub(in crate::menu) fn kept_removal_force(&self, scope: &Scope, workspace: &str) -> bool {
        self.kept_removals
            .iter()
            .any(|removal| removal.force && removal.matches(scope, workspace))
    }

    pub(in crate::menu) fn record_kept_removal(
        &mut self,
        scope: Scope,
        workspace: String,
        request: String,
        force: bool,
    ) {
        self.kept_removals
            .retain(|removal| !removal.matches(&scope, &workspace));
        self.kept_removals.push(KeptRemoval {
            scope,
            workspace,
            pending: Some(request),
            force,
            started: Instant::now(),
        });
    }

    pub(in crate::menu) fn take_kept_removal(&mut self, request: &str) -> Option<KeptRemoval> {
        let index = self
            .kept_removals
            .iter()
            .position(|removal| removal.pending.as_deref() == Some(request))?;
        Some(self.kept_removals.remove(index))
    }

    pub(in crate::menu) fn keep_forced_kept_removal(&mut self, scope: &Scope, workspace: &str) {
        self.kept_removals
            .retain(|removal| !removal.matches(scope, workspace));
        self.kept_removals.push(KeptRemoval {
            scope: scope.clone(),
            workspace: workspace.to_owned(),
            pending: None,
            force: true,
            started: Instant::now(),
        });
    }

    pub(crate) fn forget_kept_removal(&mut self, scope: &Scope, workspace: &str) {
        self.kept_removals
            .retain(|removal| !removal.matches(scope, workspace));
    }
}
