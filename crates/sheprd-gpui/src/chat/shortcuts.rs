//! Text shortcuts in a chat's composer (`crate::text_shortcuts`): listed
//! first when the draft is a slash, and in the popover of their own button.
//! As on the phone, a shortcut sends at once when nothing else is drafted,
//! and otherwise joins the draft.

use super::chats::{ChatInput, Menu};
use crate::{
    SheprdWindow,
    text_shortcuts::{self, Store},
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{SlashCommand, Transcript, assist};
use sheprd_remote_control::control::shortcuts::TextShortcut;

/// Shortcuts the slash list shows at once, above the agent's commands.
pub(crate) const SLASH_SHORTCUTS: usize = 8;

/// One row of the slash list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Completion<'a> {
    Shortcut(&'a TextShortcut),
    /// Sheprd's own `/resume`, which opens its picker.
    Resume,
    Suggestions,
    Command(&'a SlashCommand),
}

/// What taking a row of the slash list uses, owned so the list's borrow
/// can end first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Chosen {
    /// A shortcut's id and text.
    Shortcut {
        id: String,
        text: String,
    },
    /// The `/resume` picker.
    Resume,
    Suggestions,
    /// A command's name.
    Command(String),
}

impl Completion<'_> {
    pub(crate) fn chosen(&self) -> Chosen {
        match self {
            Self::Shortcut(shortcut) => Chosen::Shortcut {
                id: shortcut.id.clone(),
                text: shortcut.text.clone(),
            },
            Self::Resume => Chosen::Resume,
            Self::Suggestions => Chosen::Suggestions,
            Self::Command(command) => Chosen::Command(command.name.clone()),
        }
    }
}

/// What the slash list offers for `text`: the person's shortcuts (never a
/// reserved one) whose label or text holds what follows the slash, then the agent's commands
/// that name completes to, then local pickers. An exact `/suggestions` wins
/// even over a shortcut whose body happens to contain the word.
pub(crate) fn completions<'a>(
    shortcuts: &'a [TextShortcut],
    transcript: &'a Transcript,
    text: &str,
    resume: bool,
) -> Vec<Completion<'a>> {
    let typed = text
        .strip_prefix('/')
        .filter(|typed| !typed.contains(char::is_whitespace));
    let Some(typed) = typed else {
        return Vec::new();
    };
    let resume = resume && super::resume::offered(text);
    let suggestions = super::next_steps::COMMAND.starts_with(typed);
    if typed == super::next_steps::COMMAND {
        return vec![Completion::Suggestions];
    }
    shortcuts
        .iter()
        .filter(|shortcut| !shortcut.is_reserved() && text_shortcuts::matches(shortcut, typed))
        .take(SLASH_SHORTCUTS)
        .map(Completion::Shortcut)
        .chain(
            assist::completions(transcript, text)
                .into_iter()
                .filter(move |command| !resume || command.name != super::resume::COMMAND)
                .filter(|command| command.name != super::next_steps::COMMAND)
                .map(Completion::Command),
        )
        .chain(resume.then_some(Completion::Resume))
        .chain(suggestions.then_some(Completion::Suggestions))
        .collect()
}

/// The shortcuts the popover lists for `query`, most used first, never a
/// reserved one.
pub(crate) fn found<'a>(
    shortcuts: &'a [TextShortcut],
    query: &'a str,
) -> impl Iterator<Item = &'a TextShortcut> + 'a {
    shortcuts
        .iter()
        .filter(move |shortcut| !shortcut.is_reserved() && text_shortcuts::matches(shortcut, query))
}

/// Where a shortcut was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    /// From the slash list: it takes the place of the `/query` typed.
    Slash,
    /// From its button's popover: the draft stays.
    Button,
}

/// What choosing a shortcut does to `draft`, the composer's text once a
/// slash query is taken out: the prompt to send at once when nothing else
/// was drafted (`alone`), else the draft it becomes.
pub(crate) fn applied(draft: &str, alone: bool, text: &str) -> (String, bool) {
    if alone && draft.trim().is_empty() {
        (text.to_owned(), true)
    } else {
        (text_shortcuts::drafted(draft, text), false)
    }
}

impl SheprdWindow {
    /// Uses the shortcut (`id`, `text`) in the chat over `pane_id` and records
    /// its use so most-used shortcuts stay at the top.
    pub(super) fn use_chat_shortcut(
        &mut self,
        pane_id: &str,
        id: &str,
        text: &str,
        picked: Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.input() != ChatInput::Composer {
            return;
        }
        pane.completion = 0;
        let Some(input) = pane.composer.clone() else {
            return;
        };
        let draft = match picked {
            Picked::Slash => "",
            Picked::Button => input.read(cx).text(),
        };
        let nothing_else = pane.attachments.is_empty() && pane.uploading == 0;
        let (next, send) = applied(draft, nothing_else, text);
        input.update(cx, |input, cx| input.set_text_at(&next, next.len(), cx));
        if send {
            self.submit_chat_prompt(pane_id, &input, cx);
        } else if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.send = pane.send_button(&next);
        }
        Store::record_use(cx, id);
        let focus = input.read(cx).focus.clone();
        window.focus(&focus, cx);
        self.redraw_terminal(cx);
        cx.notify();
    }

    /// Appends the shortcut (`id`, `text`) to the composer with a trailing
    /// newline without sending so more shortcuts can follow before sending.
    /// From the shortcuts popover, the popover stays open and defers recording
    /// use until it closes so MostUsed sorting does not reorder rows mid-pick.
    pub(super) fn stage_chat_shortcut(
        &mut self,
        pane_id: &str,
        id: &str,
        text: &str,
        picked: Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.input() != ChatInput::Composer {
            return;
        }
        pane.completion = 0;
        let Some(input) = pane.composer.clone() else {
            return;
        };
        let keep_popover = picked == Picked::Button && pane.menu == Some(Menu::Shortcuts);
        let draft = match picked {
            Picked::Slash => "",
            Picked::Button => input.read(cx).text(),
        };
        let next = text_shortcuts::drafted_line(draft, text);
        input.update(cx, |input, cx| input.set_text_at(&next, next.len(), cx));
        if let Some(pane) = self.chats.pane_mut(pane_id) {
            pane.send = pane.send_button(&next);
            if keep_popover {
                pane.pending_shortcut_uses.push(id.to_owned());
            }
        }
        if !keep_popover {
            Store::record_use(cx, id);
            let focus = input.read(cx).focus.clone();
            window.focus(&focus, cx);
        }
        self.redraw_terminal(cx);
        cx.notify();
    }

    /// Records any shortcut uses deferred while the shortcuts popover stayed
    /// open for multi-selection.
    pub(super) fn flush_chat_shortcut_uses(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if pane.pending_shortcut_uses.is_empty() {
            return;
        }
        let used = std::mem::take(&mut pane.pending_shortcut_uses);
        Store::record_uses(cx, &used);
    }

    /// Cmd/Ctrl+Enter in the popover's search: stages the first match into the
    /// draft with a trailing newline while keeping the popover open.
    pub(super) fn stage_first_chat_shortcut(
        &mut self,
        pane_id: &str,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let list = Store::current(cx);
        let Some((id, text)) = found(&list.shortcuts, query)
            .next()
            .map(|shortcut| (shortcut.id.clone(), shortcut.text.clone()))
        else {
            return false;
        };
        self.stage_chat_shortcut(pane_id, &id, &text, Picked::Button, window, cx);
        true
    }

    /// Opens or closes the shortcuts' popover over the composer.
    pub(super) fn toggle_chat_shortcuts(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_chat_menu(pane_id, Menu::Shortcuts, window, cx);
    }

    /// Enter in the popover's search: the first shortcut it finds.
    pub(super) fn pick_first_chat_shortcut(
        &mut self,
        pane_id: &str,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = Store::current(cx);
        let picked = found(&list.shortcuts, query)
            .next()
            .map(|shortcut| (shortcut.id.clone(), shortcut.text.clone()));
        self.toggle_chat_shortcuts(pane_id, window, cx);
        if let Some((id, text)) = picked {
            self.use_chat_shortcut(pane_id, &id, &text, Picked::Button, window, cx);
        }
    }

    /// Closes the popover and opens the shortcuts' page in Settings.
    pub(super) fn edit_chat_shortcuts(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .chats
            .pane(pane_id)
            .is_some_and(|pane| pane.menu == Some(Menu::Shortcuts))
        {
            self.toggle_chat_shortcuts(pane_id, window, cx);
        }
        crate::settings_window::open_text_shortcuts(cx.entity().downgrade(), cx);
    }
}

#[cfg(test)]
mod tests;
