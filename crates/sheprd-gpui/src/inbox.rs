//! The floating inbox: a small panel over any app with the agents waiting on
//! the user, on the left, and what the chosen one asks, on the right, where
//! it is answered. Finished agents follow, with their suggested replies.
//!
//! It reads the open windows' own agents and chats (`items`) and answers
//! through them (`crate::agent_answers`), so it keeps no connection and
//! nothing of its own. It opens from a system-wide shortcut (`shortcut`),
//! the command, or the menu, and closes as soon as another window takes the
//! keyboard, which on macOS goes back to the app the user came from.
// i18n: migrated

mod items;
#[cfg(feature = "integration-test")]
pub(crate) mod native;
mod panel;
#[cfg(any(test, feature = "integration-test"))]
mod samples;
pub(crate) mod shortcut;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
mod view;

use gpui::{App, Bounds, Global, WindowBackgroundAppearance, WindowHandle, WindowKind, px, size};
use panel::Panel;
use serde::Deserialize;
use std::time::Duration;

/// The window, with room around the panel for its shadow.
const SIZE: (f32, f32) = (580., 430.);

/// `[inbox]`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct InboxConfig {
    /// The system-wide shortcut that opens it; empty for none.
    pub shortcut: String,
    /// How long an answer given here or in the Overview can be taken back
    /// before it goes out, in milliseconds; 0 sends it at once.
    pub undo_ms: u64,
}

impl InboxConfig {
    /// Longer, and the agent waits for an answer the user thinks it has.
    const MAX_UNDO_MS: u64 = 10_000;

    pub(crate) fn undo(&self) -> Duration {
        Duration::from_millis(self.undo_ms)
    }

    pub(crate) fn check(&self) -> Result<(), crate::config::Error> {
        if self.undo_ms > Self::MAX_UNDO_MS {
            return Err(crate::config::Error::InvalidInboxUndo);
        }
        Ok(())
    }
}

impl Default for InboxConfig {
    fn default() -> Self {
        // On Linux, taking one costs a thread that looks for it many times a
        // second, and only X11 can: there it is the user's choice.
        let shortcut = if cfg!(target_os = "linux") {
            ""
        } else {
            shortcut::CHOICES[0]
        };
        Self {
            shortcut: shortcut.into(),
            undo_ms: 1500,
        }
    }
}

impl crate::SheprdWindow {
    /// Takes the configured shortcut once this window loads another one.
    pub(crate) fn poll_inbox_shortcut(&mut self, cx: &mut App) {
        let wanted = &self.config.inbox.shortcut;
        if self.inbox_shortcut.as_ref() != Some(wanted) {
            shortcut::apply(wanted, cx);
            self.inbox_shortcut = Some(wanted.clone());
        }
    }
}

/// The open panel, or that one is opening.
#[derive(Default)]
enum Shown {
    #[default]
    Closed,
    Opening,
    Open(WindowHandle<Panel>),
}

impl Global for Shown {}

/// Opens the inbox, or closes it.
pub(crate) fn toggle(cx: &mut App) {
    // The command may run inside a window's own update, which the panel's
    // first look at the windows must wait for.
    cx.defer(|cx| match cx.default_global::<Shown>() {
        Shown::Opening => {}
        Shown::Open(panel) => {
            let panel = *panel;
            cx.set_global(Shown::Closed);
            // Closed from its side already, when this fails.
            if panel
                .update(cx, |_, window, _| window.remove_window())
                .is_err()
            {
                open(cx);
            }
        }
        Shown::Closed => open(cx),
    });
}

fn open(cx: &mut App) {
    cx.set_global(Shown::Opening);
    let display = cx.active_window().and_then(|window| {
        window
            .update(cx, |_, window, cx| window.display(cx))
            .ok()
            .flatten()
    });
    let size = size(px(SIZE.0), px(SIZE.1));
    let bounds = Bounds::centered(display.map(|display| display.id()), size, cx);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        // An X11 pop-up never gets the keyboard.
        kind: if cfg!(target_os = "linux") {
            WindowKind::Floating
        } else {
            WindowKind::PopUp
        },
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    crate::opening::window(
        options,
        |window, cx| gpui::AppContext::new(cx, |cx| Panel::new(window, cx)),
        |opened, cx| {
            let shown = match opened {
                Ok(panel) => Shown::Open(panel),
                Err(error) => {
                    tracing::warn!(%error, "Cannot open the floating inbox");
                    Shown::Closed
                }
            };
            cx.set_global(shown);
        },
        cx,
    );
}
