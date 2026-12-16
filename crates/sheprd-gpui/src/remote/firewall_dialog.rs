//! The firewalld approval window: what the change will do to the firewall,
//! and the two answers it offers — Allow, which carries the change out and
//! meets the system's password dialog, and Not now, which leaves the port
//! closed and lets Settings say so. It is a window of its own, one for the
//! app, opened when a service change's plan needs the person's approval, so
//! the system password dialog never arrives unannounced.
//!
//! A background event can open it, so it carries the app's modal keyboard
//! contract: Escape is Not now, and Allow takes Enter only after F6 has put
//! focus on it, with the same validation for keyboard and pointer. Nothing
//! else has the keyboard when a background event opens a window, so the
//! dialog takes focus as it is built, or those keys reach nothing until the
//! person reaches for the pointer first.

use super::{DialogTone, dialog_button, supervisor::Supervisor};
use crate::{fonts::StyledFont, i18n::fl, log_window::Appearance};
use gpui::{prelude::*, *};
use sheprd_remote_control::app::firewalld::Change;

/// The open firewall dialog, so opening it again brings it forward rather
/// than starting a second dialog.
#[derive(Default)]
pub struct FirewallDialogHandle(pub(crate) Option<WindowHandle<FirewallDialog>>);
impl Global for FirewallDialogHandle {}

/// The approval window's entity: the change waiting for the answer, which
/// picks the words it shows.
pub(crate) struct FirewallDialog {
    /// The change the approval would carry out. A newer plan that arrives
    /// while this window is open replaces it.
    change: Change,
    /// The window's own focus, where a button's activation returns to.
    focus: FocusHandle,
    /// The Allow button's focus: F6 puts it there, and only from there
    /// does Enter carry the approval out.
    confirm_focus: FocusHandle,
}

impl FirewallDialog {
    pub(crate) fn new(change: Change, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dialog = Self {
            change,
            focus: cx.focus_handle(),
            confirm_focus: cx.focus_handle(),
        };
        // A background event opens this window, and no other window holds
        // the keyboard for it: without taking focus here, Escape and F6
        // reach nothing until the person clicks first.
        window.focus(&dialog.focus, cx);
        dialog
    }

    /// A newer plan that arrived while this window is open replaces the
    /// change it was showing.
    pub(super) fn set_change(&mut self, change: Change) {
        self.change = change;
    }

    /// The change the dialog shows now, for the tests that read what a
    /// dialog opened while the plan moved is asking about.
    #[cfg(test)]
    pub(crate) fn change(&self) -> Change {
        self.change
    }

    /// What the change will do, in the app's language.
    fn body(&self) -> String {
        match self.change {
            Change::Open { port } => fl!("remote-firewall-open", port = port.to_string()),
            Change::Move { from, to } => fl!(
                "remote-firewall-move",
                from = from.to_string(),
                to = to.to_string()
            ),
            Change::Rezone { port } => fl!("remote-firewall-rezone", port = port.to_string()),
            Change::Close { port } => fl!("remote-firewall-close", port = port.to_string()),
        }
    }

    /// The window's keys. A key held or modified across a change cannot
    /// confirm the answer, Allow takes Enter only after F6, and Escape is
    /// Not now: closing the window is the answer, as its close button is.
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let plain = event.keystroke.modifiers == Modifiers::default();
        if key == "enter" && (event.is_held || !plain) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if !plain {
            return;
        }
        if key == "f6" {
            if !event.is_held {
                window.focus(&self.confirm_focus, cx);
            }
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if self.confirm_focus.is_focused(window) && matches!(key, "enter" | "space") {
            // The focused button owns activation on release.
            cx.stop_propagation();
            return;
        }
        if key == "escape" {
            cx.stop_propagation();
            window.remove_window();
            return;
        }
        if key == "enter" {
            // Allow waits for F6 to focus it first.
            cx.stop_propagation();
            window.prevent_default();
        }
    }
}

impl Render for FirewallDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let appearance = cx.global::<Appearance>();
        let theme = &appearance.theme;
        let font = &appearance.config.ui;
        let header = crate::titlebar::header(theme, window, |window, _| {
            window.remove_window();
        });
        let root = div()
            .key_context("FirewallDialog")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .text_font(font)
            .text_size(px(font.size))
            .line_height(px(font.line_height()))
            .children(header)
            // The change waits in a padded body of its own: padding the root
            // instead would inset the titlebar from the window's edges, leaving
            // a band of the surface colour around the bar.
            .child(
                div()
                    .id("remote-firewall-body")
                    .flex_grow(1.)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .p(px(16.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(fl!("remote-firewall-heading")),
                    )
                    .child(div().flex_grow(1.).child(self.body()))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                dialog_button(
                                    theme,
                                    "firewall-decline",
                                    fl!("remote-firewall-decline"),
                                    DialogTone::Plain,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |_, _, window, cx| {
                                        Supervisor::decline_firewall(cx);
                                        window.remove_window();
                                    },
                                )),
                            )
                            .child(
                                dialog_button(
                                    theme,
                                    "firewall-allow",
                                    fl!("remote-firewall-allow"),
                                    DialogTone::Primary,
                                    true,
                                )
                                .map(|button| {
                                    crate::menu::explicit_confirmation(
                                        button,
                                        theme,
                                        &self.confirm_focus,
                                        self.focus.clone(),
                                    )
                                })
                                .on_click(cx.listener(
                                    |_, _, window, cx| {
                                        Supervisor::approve_firewall(cx);
                                        window.remove_window();
                                    },
                                )),
                            ),
                    ),
            );
        crate::titlebar::frame(window, theme.active, false, root)
    }
}
