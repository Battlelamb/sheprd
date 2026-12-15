//! Removing a kept linked worktree off the UI thread and closing its workspace.

use super::KeptDone;
use crate::{
    SheprdWindow,
    i18n::{Localize, fl},
};
use gpui::*;
use sheprd_client::ConnectTarget;
use sheprd_remote::work;
use std::sync::atomic::AtomicBool;

impl SheprdWindow {
    /// Opens the delete dialog of a kept linked checkout: its folder is the
    /// checkout, so only its archive script is left to read.
    pub(in crate::menu) fn open_kept_deletion(&mut self, cx: &mut Context<Self>) {
        let path = self
            .menu
            .target
            .as_ref()
            .filter(|target| target.can_delete())
            .and(self.kept_checkout());
        let force = self.menu.target.as_ref().is_some_and(|target| {
            let scope = crate::browser::scope(&self.endpoints[self.selected_endpoint]);
            self.kept_removal_force(&scope, &target.id)
        });
        let mut deletion = crate::menu::state::Deletion::new(None, force);
        deletion.path = path;
        if deletion.path.is_none() {
            self.menu.error = Some(fl!("menu-state-no-linked-checkout"));
        }
        self.menu.deletion = Some(deletion);
        self.read_archive_script(cx);
    }

    /// Removes the kept linked checkout the delete dialog names off the UI
    /// thread; the dialog closes at once while the sidebar shows progress and
    /// the next tick closes its workspace. A dirty checkout stays and arms
    /// force for the next delete dialog.
    pub(in crate::menu) fn remove_kept_worktree(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(deletion) = &self.menu.deletion else {
            return false;
        };
        if deletion.pending.is_some() {
            return false;
        }
        let (Some(path), Some(workspace)) = (
            deletion.path.clone(),
            self.menu.target.as_ref().map(|target| target.id.clone()),
        ) else {
            return false;
        };
        let scope = crate::browser::scope(&self.endpoints[self.selected_endpoint]);
        if self.kept_removal_pending(&scope, &workspace) {
            return false;
        }
        let force = deletion.force;
        let request = format!("kept-{}", uuid::Uuid::new_v4().simple());
        self.record_kept_removal(scope, workspace.clone(), request.clone(), force);
        self.local_error = None;
        self.menu.error = None;
        self.remove_kept_checkout_for(request, workspace, path, force, None, cx);
        true
    }

    /// Removes the kept linked checkout at `path` off the UI thread, as no
    /// dialog asked, such as once its archive script succeeded or its pull
    /// request merged; the next tick closes its kept `workspace`, or keeps
    /// it and says why.
    pub(crate) fn remove_kept_checkout(
        &mut self,
        workspace: String,
        path: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let request = format!("kept-{}", uuid::Uuid::new_v4().simple());
        self.remove_kept_checkout_for(request, workspace, path, force, None, cx);
    }

    pub(crate) fn remove_archived_kept_checkout(
        &mut self,
        scope: &crate::browser::Scope,
        target: &ConnectTarget,
        workspace: String,
        path: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.endpoints.iter().position(|endpoint| {
            crate::browser::scope(endpoint) == *scope && endpoint.connection.target == *target
        }) else {
            return;
        };
        self.remove_kept_checkout_at(
            (index, format!("kept-{}", uuid::Uuid::new_v4().simple())),
            workspace,
            path,
            force,
            None,
            cx,
        );
    }

    /// Removes a merged cleanup's kept checkout in the background; answers
    /// the request ID its result comes back under.
    pub(crate) fn remove_merged_kept_checkout(
        &mut self,
        workspace: String,
        path: String,
        candidate: crate::merged_cleanup::Candidate,
        cx: &mut Context<Self>,
    ) -> String {
        let request = format!("kept-{}", uuid::Uuid::new_v4().simple());
        self.remove_kept_checkout_for(request.clone(), workspace, path, false, Some(candidate), cx);
        request
    }

    fn remove_kept_checkout_for(
        &mut self,
        request: String,
        workspace: String,
        path: String,
        force: bool,
        merged: Option<crate::merged_cleanup::Candidate>,
        cx: &mut Context<Self>,
    ) {
        self.remove_kept_checkout_at(
            (self.selected_endpoint, request),
            workspace,
            path,
            force,
            merged,
            cx,
        );
    }

    fn remove_kept_checkout_at(
        &mut self,
        request: (usize, String),
        workspace: String,
        path: String,
        force: bool,
        merged: Option<crate::merged_cleanup::Candidate>,
        cx: &mut Context<Self>,
    ) {
        let (index, request) = request;
        let scope = crate::browser::scope(&self.endpoints[index]);
        let target = self.endpoints[index].connection.target.clone();
        let expected = target.clone();
        let identity = self.kept_checkout_identity(index, &workspace);
        let removed = cx.background_executor().spawn(async move {
            let cancelled = AtomicBool::new(false);
            remove_kept_checkout_on(&target, identity, &path, force, merged.as_ref(), &cancelled)
        });
        cx.spawn(async move |this, cx| {
            let result = removed.await;
            let _ = this.update(cx, |this, cx| {
                this.kept_worktree_done.push(KeptDone::Removed {
                    request,
                    scope,
                    target: expected,
                    workspace,
                    result,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The repository and branch of the linked checkout of the kept
    /// `workspace` on endpoint `index`, which a removal checks the folder
    /// still is; `None` when it is not a linked checkout.
    pub(crate) fn kept_checkout_identity(
        &self,
        index: usize,
        workspace: &str,
    ) -> Option<(String, Option<String>)> {
        self.sessions(index).core.as_ref().and_then(|session| {
            let workspace = session.workspace(workspace)?;
            let tree = workspace.worktree.as_ref().filter(|tree| tree.linked)?;
            Some((tree.key.clone(), workspace.branch.clone()))
        })
    }

    /// Closes a removed checkout's workspace, or reports why it stayed in
    /// the local error and any reopened delete dialog, arming force when dirty.
    pub(super) fn finish_kept_removal(
        &mut self,
        (request, scope, workspace): (&str, &crate::browser::Scope, &str),
        tracked: Option<crate::menu::KeptRemoval>,
        result: crate::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog_open = self.menu.page
            == Some(crate::menu::Page::Dialog(
                crate::menu::WorkspaceAction::DeleteWorktree,
            ))
            && self.menu_target_current()
            && crate::browser::scope(&self.endpoints[self.selected_endpoint]) == *scope
            && self.menu.target.as_ref().is_some_and(|target| {
                target.keeper == sheprd_session::Keeper::App && target.id == workspace
            });
        let asked_in_dialog = self
            .menu
            .deletion
            .as_ref()
            .is_some_and(|deletion| deletion.pending.as_deref() == Some(request));
        let matching_dialog = dialog_open && (tracked.is_some() || asked_in_dialog);
        match result {
            Ok(()) => {
                self.forget_kept_removal(scope, workspace);
                if matching_dialog {
                    self.dismiss_menu(window, cx);
                }
                self.close_kept_workspace_in(scope, workspace, window, cx);
            }
            Err(error) => {
                let dirty = matches!(
                    error,
                    crate::Error::Remote(sheprd_remote::Error::Work(work::Error::Dirty))
                );
                let from_dialog = tracked.is_some() || asked_in_dialog;
                let force = dirty || tracked.as_ref().is_some_and(|removal| removal.force);
                if from_dialog && force {
                    self.keep_forced_kept_removal(scope, workspace);
                }
                if matching_dialog {
                    if let Some(deletion) = &mut self.menu.deletion {
                        if deletion.pending.as_deref() == Some(request) {
                            deletion.pending = None;
                        }
                        deletion.force |= force;
                    }
                    self.menu.error = Some(error.localize());
                }
                self.local_error = Some(error.localize());
                cx.notify();
            }
        }
    }
}

/// Removes the kept linked checkout at `path` on `target` when it is still
/// the repository and branch `identity` says. Blocking: call only on the
/// background executor.
pub(crate) fn remove_kept_checkout_on(
    target: &ConnectTarget,
    identity: Option<(String, Option<String>)>,
    path: &str,
    force: bool,
    merged: Option<&crate::merged_cleanup::Candidate>,
    cancelled: &AtomicBool,
) -> crate::Result<()> {
    let host = work::host_for_kept(target)?;
    // A directory can be replaced while a dialog or archive is open. Its
    // old workspace never authorizes the replacement.
    let (key, branch) = identity.ok_or(crate::Error::StaleWorkspace)?;
    let current = work::identity(&host, path, cancelled)?;
    if !current.linked || current.key != key || current.branch != branch {
        return Err(crate::Error::StaleWorkspace);
    }
    if let Some(candidate) = merged {
        crate::merged_cleanup::verify_kept_removal_on(target, candidate, path, cancelled)?;
    }
    work::remove(&host, path, force, cancelled).map_err(crate::Error::from)
}
