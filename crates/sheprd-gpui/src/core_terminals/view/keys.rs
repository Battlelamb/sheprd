//! Keys a program asked for beyond typed text, under the kitty keyboard
//! protocol: printable keys as key events when it wants every key, and
//! releases when it wants those. By default typing stays text, which the
//! input handler commits, so layouts, dead keys, and IMEs keep working.

use super::{CoreTerminalView, paste};
use crate::terminal::key_input;
use gpui::{prelude::*, *};
use sheprd_backend::{ClientKeyCode, ClientKeyKind, ClientPaneInputEvent};

/// A printable key as a key event, for a program that asked for every key.
/// Only a key typed bare or with Shift: `key_input` already sends Control
/// and Alt chords it means as keys, so one with Control or Alt that reaches
/// here types a character (Windows AltGr, macOS Option typing characters)
/// and stays text, as does a key that composes (a dead key types nothing
/// yet).
pub(crate) fn printable_key(keystroke: &Keystroke, is_held: bool) -> Option<ClientPaneInputEvent> {
    let modifiers = keystroke.modifiers;
    if modifiers.platform || modifiers.function || modifiers.control || modifiers.alt {
        return None;
    }
    let text = keystroke.key_char.as_deref()?;
    let mut key = keystroke.key.chars();
    let code = match (key.next(), key.next(), keystroke.key.as_str()) {
        (_, _, "space") => ' ',
        (Some(code), None, _) => code,
        _ => return None,
    };
    let shifted = modifiers
        .shift
        .then(|| text.chars().next())
        .flatten()
        .filter(|shifted| *shifted != code)
        .map(u32::from);
    Some(ClientPaneInputEvent::Key {
        code: ClientKeyCode::Char(code),
        modifiers: u8::from(modifiers.shift),
        kind: if is_held {
            ClientKeyKind::Repeat
        } else {
            ClientKeyKind::Press
        },
        repeat_count: 1,
        shifted_codepoint: shifted,
        generated_text: Some(text.to_owned()),
        tracks_release: false,
        physical_key_id: None,
        windows_record: None,
    })
}

impl CoreTerminalView {
    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Typing in the find bar or copy mode's prompt is the field's, not
        // the terminal's.
        if self.find_focused(window, cx) || self.copy_search_focused(window, cx) {
            return;
        }
        if self.copy_mode_active() {
            self.copy_mode_key(event, window, cx);
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key == "escape" && self.cancel_paste() {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // Cmd-C copies a selection, as the window's copy does a Herdr pane's.
        // Ctrl-C does too only while `copy_on_select` is off, as in Herdr,
        // where the highlight waits for that copy; a selection the release
        // already copied must not stop Ctrl-C from interrupting the program.
        let copies = if modifiers.platform {
            !modifiers.control && !modifiers.shift
        } else {
            modifiers.control && (modifiers.shift || !self.look.copy_on_select)
        };
        if copies
            && !modifiers.alt
            && event.keystroke.key.eq_ignore_ascii_case("c")
            && self.copy_selection()
        {
            self.announce_copy();
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // Cmd-A, or Ctrl-Shift-A on Linux and Windows, where plain Ctrl-A
        // stays the pane's, selects the terminal's retained history and screen.
        let selects_all = if modifiers.platform {
            !modifiers.control && !modifiers.shift
        } else {
            crate::controls::CTRL_SHORTCUTS && modifiers.control && modifiers.shift
        };
        if selects_all
            && !modifiers.alt
            && event.keystroke.key.eq_ignore_ascii_case("a")
            && self.select_all(cx)
        {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if self.remote
            && modifiers.control
            && !modifiers.platform
            && !modifiers.shift
            && !modifiers.alt
            && !modifiers.function
            && event.keystroke.key.eq_ignore_ascii_case("v")
        {
            self.paste_control_v(key_input(event, false), window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // Pasting reads the clipboard here, as the window does for a Herdr
        // pane; the Herdr pane behind this one must not take it.
        let has_text = || {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| !text.is_empty())
        };
        if paste::pastes(
            &event.keystroke,
            cfg!(any(windows, target_os = "linux")),
            has_text,
        ) {
            self.paste_clipboard(window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        // The window's own shortcuts keep working over the terminal.
        self.held_keys.forget(&event.keystroke.key);
        if modifiers.platform {
            return;
        }
        // Typing ends a selection.
        if self.selection.take().is_some() {
            cx.notify();
        }
        let alt_keys = modifiers.alt
            && self
                .look
                .option_as_alt
                .sends_alt(cx.keyboard_layout().id(), crate::input::held_option_keys());
        if !self.marked.is_empty() {
            return;
        }
        // Printable text must bubble on: macOS calls the input handler only
        // for a key nothing handled. The window ignores keys while this view
        // holds focus, so none reach a Herdr 1 pane behind it. A program that
        // asked for every key gets printable keys as key events instead.
        let keys = self.screen.keys;
        let input = key_input(event, alt_keys).or_else(|| {
            keys.every_key
                .then(|| printable_key(&event.keystroke, event.is_held))
                .flatten()
        });
        if let Some(input) = input {
            let input = self
                .held_keys
                .press(&event.keystroke.key, input, keys.releases);
            self.send(input);
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    /// Releases a key sent while the program asked for releases. A key
    /// whose press went elsewhere, or arrived as text, has nothing held.
    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.held_keys.release(&event.keystroke.key) else {
            return;
        };
        if self.screen.keys.releases && self.marked.is_empty() {
            self.send(release);
            cx.stop_propagation();
        }
    }
}
