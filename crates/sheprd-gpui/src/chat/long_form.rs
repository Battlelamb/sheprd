//! The composer grown into a long-form Markdown editor, for messages too
//! long to think through in a few rows: the button beside the microphone
//! grows the composer up over most of the conversation, with a Markdown
//! toolbar, a preview, and a word count. It edits the same field, so what
//! is typed is the chat's draft and is kept as the small composer's is.

pub(crate) mod format;

use crate::{
    SheprdWindow,
    release_notes::{self, Limits, Line},
};
use gpui::{Context, EntityInputHandler, Window};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// What the long-form editor shows for one chat.
#[derive(Default)]
pub(crate) struct LongForm {
    /// The composer shows as the long-form editor.
    pub(crate) open: bool,
    /// The editor shows the draft rendered rather than its Markdown.
    pub(crate) preview: bool,
    /// Words in the draft, as the poll last counted them.
    pub(crate) words: usize,
    /// Where the draft stands on disk.
    pub(crate) kept: super::drafts::Kept,
    /// The toolbar slot's width as last laid out, which decides how many
    /// buttons show before the rest move under its "…" button.
    pub(crate) toolbar: Rc<Cell<Option<f32>>>,
    /// What holds the keyboard while Preview shows, so its keys still
    /// reach the editor with the field off screen.
    pub(crate) preview_focus: Option<gpui::FocusHandle>,
    /// The "…" menu of the buttons that do not fit is open.
    pub(crate) more: bool,
    /// The preview's lines, with the draft and the cut note they were
    /// parsed for, parsed again only when either changes.
    preview_lines: RefCell<Option<Drawn>>,
}

/// The draft and the cut note a preview was parsed for, and its lines.
type Drawn = (String, String, Rc<[Line]>);

/// How much of a draft the preview draws: past the longest prompt a chat
/// sends, and more lines than a message reads as, it says it stops.
const PREVIEW: Limits = Limits {
    body: sheprd_chat_protocol::MAX_PROMPT_SIZE,
    lines: 4000,
    line: 16 * 1024,
};

impl LongForm {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.preview = false;
        self.more = false;
    }

    /// Follows the draft's words and where it stands on disk, which
    /// typing does not redraw the window for. Whether either changed.
    pub(crate) fn sync(&mut self, text: &str, kept: super::drafts::Kept) -> bool {
        let words = text.split_whitespace().count();
        let changed = self.words != words || self.kept != kept;
        self.words = words;
        self.kept = kept;
        changed
    }

    /// The preview's lines for `text`, ending with a note where the
    /// preview stops short of a draft too long to draw in full. The note
    /// follows the app's language, so a change of language parses again.
    pub(crate) fn preview(&self, text: &str) -> Rc<[Line]> {
        let note = crate::i18n::fl!("chat-long-form-cut");
        let mut cached = self.preview_lines.borrow_mut();
        if let Some((drawn, noted, lines)) = cached.as_ref()
            && drawn == text
            && *noted == note
        {
            return lines.clone();
        }
        let (mut lines, cut) = release_notes::parse_within(text, PREVIEW);
        if cut {
            lines.push(release_notes::note(&note));
        }
        let lines: Rc<[Line]> = lines.into();
        *cached = Some((text.to_owned(), note, lines.clone()));
        lines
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
        let text = input.read(cx).text().to_owned();
        pane.long_form
            .sync(&text, super::drafts::Drafts::kept(cx, &text));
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
        if preview {
            let focus = pane
                .long_form
                .preview_focus
                .get_or_insert_with(|| cx.focus_handle())
                .clone();
            window.focus(&focus, cx);
        } else if let Some(input) = pane.composer.clone() {
            let focus = input.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Opens or closes the menu of the toolbar's buttons that do not fit.
    pub(in crate::chat) fn set_chat_long_form_more(
        &mut self,
        pane_id: &str,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.chats.pane_mut(pane_id)
            && pane.long_form.more != open
        {
            pane.long_form.more = open;
            cx.notify();
        }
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
        pane.long_form.more = false;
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
        let in_field = input.read(cx).focus.is_focused(window);
        let in_preview = pane.long_form.preview
            && pane
                .long_form
                .preview_focus
                .as_ref()
                .is_some_and(|focus| focus.is_focused(window));
        if input.read(cx).is_composing() || !(in_field || in_preview) {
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
            "enter" if in_field && (!modifiers.modified() || modifiers == shift()) => {
                input.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "\n", window, cx)
                });
            }
            // Preview has nothing to write a line into; Enter never sends.
            "enter" if !in_field => {}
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
