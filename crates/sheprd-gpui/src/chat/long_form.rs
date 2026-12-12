//! The composer grown into a long-form Markdown editor, for messages too
//! long to think through in a few rows: the button beside the microphone
//! grows the composer up over most of the conversation, with a Markdown
//! toolbar, a preview, and a word count. It edits the same field, so what
//! is typed is the chat's draft and is kept as the small composer's is.

pub(crate) mod format;

use crate::SheprdWindow;
use gpui::{Context, EntityInputHandler, Window};

/// What the long-form editor shows for one chat.
#[derive(Default)]
pub(crate) struct LongForm {
    /// The composer shows as the long-form editor.
    pub(crate) open: bool,
    /// The editor shows the draft rendered rather than its Markdown.
    pub(crate) preview: bool,
    /// Words in the draft, as the poll last counted them.
    pub(crate) words: usize,
    /// The draft waits to be written to disk.
    pub(crate) saving: bool,
    /// The preview's lines, parsed again only when the draft changes.
    pub(crate) prepared: crate::release_notes::Prepared,
}

impl LongForm {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.preview = false;
    }

    /// Follows the draft's words and whether it waits to be saved, which
    /// typing does not redraw the window for. Whether either changed.
    pub(crate) fn sync(&mut self, text: &str, saving: bool) -> bool {
        if !self.open {
            return false;
        }
        let words = text.split_whitespace().count();
        let changed = self.words != words || self.saving != saving;
        self.words = words;
        self.saving = saving;
        changed
    }
}

impl SheprdWindow {
    /// Grows the composer of the chat in `pane_id` into the long-form
    /// editor, or folds it back, keeping the keyboard in the field.
    pub(in crate::chat) fn toggle_chat_long_form(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        let open = !pane.long_form.open;
        if open {
            pane.long_form.open = true;
            pane.long_form.preview = false;
        } else {
            pane.long_form.close();
        }
        let Some(input) = pane.composer.clone() else {
            return;
        };
        let saving = super::drafts::Drafts::pending(cx);
        pane.long_form.sync(input.read(cx).text(), saving);
        input.update(cx, |input, cx| input.set_fill(open, cx));
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Shows the draft rendered, or its Markdown to edit again.
    pub(in crate::chat) fn set_chat_long_form_preview(
        &mut self,
        pane_id: &str,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.long_form.preview = preview;
        if !preview && let Some(input) = pane.composer.clone() {
            let focus = input.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Applies a toolbar mark around the composer's selection.
    pub(in crate::chat) fn format_chat_long_form(
        &mut self,
        pane_id: &str,
        mark: format::Mark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.long_form.preview = false;
        let Some(input) = pane.composer.clone() else {
            return;
        };
        let (text, selected) = {
            let field = input.read(cx);
            format::apply(mark, field.text(), field.selection())
        };
        input.update(cx, |input, cx| input.rewrite(&text, selected, cx));
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Keys the long-form editor takes before the composer's own: Enter
    /// starts a new line, Command-Enter (Control-Enter elsewhere) sends,
    /// and Escape folds the editor. Whether it took the key.
    pub(in crate::chat) fn chat_long_form_key(
        &mut self,
        pane_id: &str,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.chats.pane(pane_id) else {
            return false;
        };
        if !pane.long_form.open {
            return false;
        }
        let Some(input) = pane.composer.clone() else {
            return false;
        };
        if input.read(cx).is_composing() || !input.read(cx).focus.is_focused(window) {
            return false;
        }
        let modifiers = event.keystroke.modifiers;
        let send = if cfg!(target_os = "macos") {
            modifiers.platform
        } else {
            modifiers.control
        };
        match event.keystroke.key.as_str() {
            "enter" if send && !modifiers.shift && !modifiers.alt => {
                self.submit_chat_prompt(pane_id, &input, cx);
            }
            "enter" if !modifiers.modified() || modifiers == shift() => {
                input.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "\n", window, cx)
                });
            }
            "escape" if !modifiers.modified() => self.toggle_chat_long_form(pane_id, window, cx),
            _ => return false,
        }
        true
    }
}

fn shift() -> gpui::Modifiers {
    gpui::Modifiers {
        shift: true,
        ..Default::default()
    }
}
