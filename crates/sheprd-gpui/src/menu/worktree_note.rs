//! Editing the note the user keeps on a checkout, from its workspace menu,
//! the sidebar line that shows it, or a shortcut, and protecting the checkout
//! from merged cleanup. Both stay in this app: neither reaches the daemon.

// i18n: migrated
use super::{
    Page, WorkspaceAction, WorkspaceMenuAction, WorkspaceTarget, workspace::popover::Label,
};
use crate::{
    NavigationTarget, SheprdWindow,
    i18n::fl,
    worktree_notes::{Checkout, Notes},
};
use gpui::*;

/// The menu row that protects the target's checkout from merged cleanup,
/// or allows cleanup again; none off a Git branch.
pub(super) fn protect_item(target: &WorkspaceTarget) -> Option<(WorkspaceMenuAction, Label)> {
    Some(if target.protected? {
        (WorkspaceMenuAction::Protect(false), Label::ALLOW_CLEANUP)
    } else {
        (WorkspaceMenuAction::Protect(true), Label::PROTECT)
    })
}

impl SheprdWindow {
    /// The rows about the menu's checkout itself: its note and its
    /// protection from merged cleanup.
    pub(super) fn checkout_items(&self) -> Vec<(WorkspaceMenuAction, Label)> {
        let note = self.note_checkout().map(|_| {
            (
                WorkspaceMenuAction::Dialog(WorkspaceAction::Note),
                Label::NOTE,
            )
        });
        let protect = self.menu.target.as_ref().and_then(protect_item);
        note.into_iter().chain(protect).collect()
    }

    /// Whether the menu's checkout is protected from merged cleanup now.
    pub(super) fn menu_checkout_protected(&self, cx: &App) -> bool {
        self.note_checkout().is_some_and(|checkout| {
            Notes::of(cx).is_some_and(|notes| {
                notes.is_protected(&checkout.endpoint, &checkout.repo_key, &checkout.branch)
            })
        })
    }

    /// Records on the menu's target whether its checkout is protected, so
    /// the menu offers the toggle that undoes the current state.
    pub(super) fn mark_menu_protection(&mut self, cx: &App) {
        let protected = self.note_checkout().map(|checkout| {
            Notes::of(cx).is_some_and(|notes| {
                notes.is_protected(&checkout.endpoint, &checkout.repo_key, &checkout.branch)
            })
        });
        if let Some(target) = self.menu.target.as_mut() {
            target.protected = protected;
        }
    }

    /// Protects the menu's checkout from merged cleanup, or allows cleanup
    /// again, then closes the menu and says what changed.
    pub(super) fn set_menu_protection(
        &mut self,
        protected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(checkout) = self.note_checkout().filter(|_| self.menu_target_current()) else {
            self.menu.error = Some(crate::Error::StaleConnection.to_string());
            cx.notify();
            return;
        };
        let branch = checkout.branch.clone();
        Notes::update(cx, |notes| notes.set_protected(checkout, protected));
        // Judged by what is saved, not by whether this click changed it:
        // another window or the CLI may have set it already.
        let saved = self.menu_checkout_protected(cx);
        self.dismiss_menu(window, cx);
        if saved != protected {
            self.show_flash(
                crate::window::Flash::warning(fl!("worktree-popover-protect-too-long")),
                cx,
            );
            return;
        }
        let flash = if protected {
            fl!("worktree-popover-protected", branch = branch)
        } else {
            fl!("worktree-popover-unprotected", branch = branch)
        };
        self.show_flash(crate::window::Flash::success(flash), cx);
        cx.notify();
    }

    /// The checkout the workspace menu's note is about, once the workspace is
    /// a Git checkout on a branch.
    pub(super) fn note_checkout(&self) -> Option<Checkout> {
        let target = self.menu.target.as_ref()?;
        Some(Checkout {
            endpoint: self.endpoints[self.selected_endpoint].id.clone(),
            repo_key: target.worktree.as_ref()?.key.clone(),
            branch: target.branch.clone()?,
        })
    }

    /// The menu's checkout's current note, if it has one.
    pub(super) fn menu_note<'a>(&self, cx: &'a App) -> Option<&'a str> {
        let checkout = self.note_checkout()?;
        Notes::of(cx)?.get(&checkout.endpoint, &checkout.repo_key, &checkout.branch)
    }

    /// The note dialog's draft: the current note, selected so typing replaces it.
    pub(super) fn note_draft(&self, cx: &App) -> String {
        self.menu_note(cx).unwrap_or_default().to_owned()
    }

    /// Opens the note dialog for `workspace` on `endpoint`, selecting that
    /// workspace first as its menu would.
    pub(crate) fn edit_worktree_note(
        &mut self,
        endpoint: &str,
        workspace: &str,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.navigate_endpoint(endpoint, NavigationTarget::Workspace(workspace), cx) {
            return;
        }
        self.open_workspace_menu(workspace, anchor, window, cx);
        self.open_note_dialog(window, cx);
    }

    /// Opens the focused workspace's note dialog.
    pub(crate) fn edit_focused_worktree_note(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The workspace in front, Herdr 1's or one the app keeps.
        let Some((_, id)) = self.browser_key() else {
            return;
        };
        self.open_workspace_menu(&id, Point::default(), window, cx);
        self.open_note_dialog(window, cx);
    }

    fn open_note_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.page != Some(Page::Workspace) {
            return;
        }
        if self.note_checkout().is_none() {
            self.dismiss_menu(window, cx);
            self.show_flash(
                crate::window::Flash::warning(fl!("worktree-popover-note-unavailable")),
                cx,
            );
            return;
        }
        self.open_workspace_dialog(WorkspaceAction::Note, window, cx);
    }

    /// Saves the draft as the checkout's note, or removes the note when the
    /// draft is empty, then closes the dialog.
    pub(super) fn save_worktree_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A composition still in progress is not text yet.
        if self
            .menu
            .input
            .as_ref()
            .is_some_and(|input| input.marked.is_some())
        {
            return;
        }
        let Some(checkout) = self.note_checkout().filter(|_| self.menu_target_current()) else {
            self.menu.error = Some(crate::Error::StaleConnection.to_string());
            cx.notify();
            return;
        };
        let text = self
            .menu
            .input
            .as_ref()
            .map_or(String::new(), |input| input.text.clone());
        Notes::update(cx, |notes| notes.set(checkout, &text));
        self.dismiss_menu(window, cx);
    }
}
