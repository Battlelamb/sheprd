//! The `:::secret` card's answers on the desktop (`docs/mobile-secret-
//! vault-plan.md`, Desktop vault): **Fill from vault** when the desktop
//! vault's list (read without unlocking) has an entry for the key in this
//! scope, and **Paste once**, which clears the clipboard right after
//! reading it. Either way the value is written by the confined writer on a
//! worker, and only the redacted receipt reaches the chat.

use super::{
    ActiveInteraction, InteractionStore, Payload, offered::SecretAnswer, render_window::card_button,
};
use crate::{SheprdWindow, vault::DesktopVault};
use gpui::{prelude::*, *};
use secrecy::ExposeSecret as _;

impl SheprdWindow {
    /// The secret card's body: what it asks for, and its answers.
    pub(super) fn render_secret_body(
        &self,
        store: Entity<InteractionStore>,
        item: &ActiveInteraction,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Payload::Secret { key, dest, .. } = &item.parsed.payload else {
            return None;
        };
        let theme = &self.theme;
        let takes = item.takes_secret();
        let answer = || SecretAnswer {
            item_id: item.id.clone(),
            key: key.clone(),
            dest: dest.clone(),
            pane: item.source.pane_id.clone(),
            workspace_root: item.workspace_root.clone(),
        };
        DesktopVault::ensure(cx);
        if let Some(root) = item.workspace_root.as_deref() {
            DesktopVault::want_repository(cx, root);
        }
        let matched = DesktopVault::matching(cx, key, item.workspace_root.as_deref());
        let fill = matched.map(|name| {
            let store = store.clone();
            let answer = answer();
            div()
                .id("secret-fill-vault")
                .map(card_button)
                .px(px(11.))
                .py(px(6.))
                .rounded(px(7.))
                .bg(rgb(0x8b6cf6))
                .text_color(rgb(0xffffff))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(takes, |button| button.cursor_pointer())
                .when(!takes, |button| button.opacity(0.5))
                .child(format!("Fill from vault ({name})"))
                .when(takes, |button| {
                    button.on_click(cx.listener(move |this, _, _, cx| {
                        this.fill_secret_from_vault(
                            store.clone(),
                            answer.clone(),
                            name.clone(),
                            cx,
                        );
                    }))
                })
        });
        let paste_store = store.clone();
        let paste_answer = answer();
        let paste = div()
            .id("secret-paste-inject")
            .map(card_button)
            .px(px(11.))
            .py(px(6.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(0x8b6cf6))
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(takes, |button| button.cursor_pointer())
            .when(!takes, |button| button.opacity(0.5))
            .child("Paste once")
            .when(takes, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    let app: &mut App = cx;
                    let Some(raw) = crate::vault::paste_once(app) else {
                        paste_store.update(cx, |s, cx| {
                            s.set_feedback(
                                &paste_answer.item_id,
                                "Clipboard is empty — copy the secret first".into(),
                            );
                            cx.notify();
                        });
                        return;
                    };
                    this.answer_secret(paste_store.clone(), paste_answer.clone(), raw, cx);
                }))
            });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .px(px(9.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(rgb(theme.active))
                        .text_size(px(11.5))
                        .child(format!(
                            "🔒 {key} → {dest} (never enters chat history or LLM context)"
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(fill)
                        .child(paste),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.muted))
                        .child("Paste once clears the clipboard right after reading it."),
                )
                .into_any_element(),
        )
    }

    /// Reads `name` from the vault on a worker, unlocking once if it is
    /// locked, then writes it where the card asks.
    fn fill_secret_from_vault(
        &mut self,
        store: Entity<InteractionStore>,
        answer: SecretAnswer,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let item_id = answer.item_id.clone();
        store.update(cx, |s, cx| {
            s.set_feedback(&item_id, format!("Reading {name} from the vault…"));
            cx.notify();
        });
        let unavailable = item_id.clone();
        let failed = store.clone();
        let window = cx.entity().downgrade();
        let started = DesktopVault::fill(cx, name, move |value, cx| match value {
            Ok(secret) => {
                let raw = secret.expose_secret().to_owned();
                let _ = window.update(cx, |window, cx| {
                    window.answer_secret(store, answer, raw, cx);
                });
            }
            Err(error) => store.update(cx, |s, cx| {
                s.set_feedback(&item_id, format!("Could not read the vault: {error}"));
                cx.notify();
            }),
        });
        if !started {
            failed.update(cx, |s, cx| {
                s.set_feedback(&unavailable, "The desktop vault is unavailable".into());
                cx.notify();
            });
        }
    }
}
