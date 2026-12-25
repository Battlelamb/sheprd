//! Sending what the composer holds: a prompt for the agent, or the code
//! or key a sign-in in progress asked for.

use super::super::chats;
use crate::{
    SheprdWindow,
    i18n::{Localize, fl},
    multiline_input::MultilineInput,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Attachment, Command, MAX_PROMPT_SIZE};

impl SheprdWindow {
    /// Typed commands belong to the window. Programmatic sends (e.g. forms)
    /// still go directly to the agent.
    pub(in crate::chat) fn submit_chat_draft(
        &mut self,
        pane_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pane) = self.chats.pane(pane_id)
            && !super::super::view::sign_in::wants_code(pane)
            && let Some(input) = &pane.composer
            && input.read(cx).text().trim().strip_prefix('/')
                == Some(super::super::next_steps::COMMAND)
        {
            self.open_chat_suggestions(pane_id, window, cx);
            return;
        }
        self.send_chat_composer(pane_id, cx);
    }

    /// Sends what the composer holds.
    pub(in crate::chat) fn send_chat_composer(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(input) = self
            .chats
            .pane(pane_id)
            .and_then(|pane| pane.composer.clone())
        else {
            return;
        };
        self.submit_chat_prompt(pane_id, &input, cx);
        cx.notify();
    }

    pub(in crate::chat) fn submit_chat_prompt(
        &mut self,
        pane_id: &str,
        input: &Entity<MultilineInput>,
        cx: &mut Context<Self>,
    ) {
        // A code or key the sign-in asked for goes to the sign-in, never to
        // the agent or the prompt history.
        if self.submit_chat_sign_in_code(pane_id, input, cx) {
            return;
        }
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        let text = input.read(cx).text().to_owned();
        if text.trim().is_empty() && pane.attachments.is_empty() && pane.uploading == 0 {
            return;
        }
        // Files still copying to an SSH host belong to this prompt; sending
        // now would leave them for the next one.
        if pane.uploading > 0 {
            pane.error = Some(fl!("chat-files-copying"));
            return;
        }
        if text.len() > MAX_PROMPT_SIZE {
            pane.error = Some(fl!("chat-prompt-too-long"));
            return;
        }
        if self.route_home_prompt(pane_id, &text, cx) {
            return;
        }
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        if !text.trim().is_empty() {
            pane.history.push(&text, pane.session.transcript());
        }
        let attachments = pane
            .attachments
            .iter()
            .map(|path| Attachment {
                path: path.to_string_lossy().into_owned(),
            })
            .collect();
        let origin = Some(pane.target.origin(cx));
        let home = pane.shows_home();
        match pane.send(Command::Prompt {
            attachments,
            origin,
            text,
        }) {
            Ok(_) => {
                if home {
                    pane.home_sent = Some(crate::motion::now());
                    if matches!(
                        pane.menu,
                        Some(chats::Menu::HomeModes | chats::Menu::HomeHosts)
                    ) {
                        pane.menu = None;
                    }
                }
                pane.next.submitted(input.read(cx).text());
                pane.error = None;
                pane.autopilot.person_sent();
                crate::chat::autopilot::forget(&pane.chat_target);
                let files = std::mem::take(&mut pane.attachments);
                if matches!(
                    pane.menu,
                    Some(chats::Menu::Shortcuts | chats::Menu::Drafts)
                ) {
                    let now = crate::motion::now();
                    pane.menu = None;
                    pane.menu_search = None;
                    pane.shortcuts.set(false, now, false);
                    pane.drafts_menu.set(false, now, 0);
                }
                let used = std::mem::take(&mut pane.pending_shortcut_uses);
                let empty_field = input
                    .read(cx)
                    .single_line_height()
                    .max(self.chat_text_size() * 1.6);
                let Some(pane) = self.chats.pane_mut(pane_id) else {
                    return;
                };
                // A sent message folds the long-form editor back to the empty
                // one-line composer height.
                pane.long_form.adjust_collapsed_height(empty_field);
                pane.long_form.close();
                input.update(cx, |input, cx| {
                    input.clear_with_files(files, cx);
                    input.set_fill(false, cx);
                });
                if !used.is_empty() {
                    crate::text_shortcuts::Store::record_uses(cx, &used);
                }
            }
            Err(error) => pane.error = Some(error.localize()),
        }
    }
}
