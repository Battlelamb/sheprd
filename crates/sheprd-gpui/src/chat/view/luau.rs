//! A Luau component in an agent message (`crate::chat::widgets::luau`): a
//! card that runs it, drawn with the mods' elements, or its source as code.

use super::super::{
    page::PageKey,
    prepared::tool::Code,
    visual::Visuals,
    widgets::luau::{Key, Shown},
};
use crate::{
    SheprdWindow,
    config::corners,
    i18n::fl,
    mods::{Axis, CHAT_COMPONENT_TARGET, Painter},
    notifications::safe_text,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::EntryId;
use sheprd_mods::{Data, Look, Node};

/// Characters of a component's error shown; the rest is cut.
const MAX_ERROR: usize = 600;

impl SheprdWindow {
    pub(super) fn render_chat_luau(
        &self,
        pane_id: &str,
        entry: EntryId,
        part: usize,
        code: &Code,
        visuals: &Visuals,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(chat) = self.chats.pane(pane_id) else {
            return div().into_any_element();
        };
        let key = PageKey { entry, part };
        if chat.code.shows_code(key) {
            let pane = pane_id.to_owned();
            let run = self
                .rich_button("chat-luau-run", fl!("chat-luau-run"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(chat) = this.chats.pane_mut(&pane) {
                        chat.code.set_shows_code(key, false);
                        chat.remeasure(key.entry);
                    }
                    cx.notify();
                }));
            return self
                .render_chat_tool_code(
                    pane_id,
                    code,
                    None,
                    visuals,
                    Some(run.into_any_element()),
                    cx,
                )
                .debug_selector(move || format!("chat-luau-code-{part}"))
                .into_any_element();
        }
        let shown = chat.widgets.luau.show((entry, part), &code.source);
        // A card frames itself, so its switch to the code sits under it.
        let framed = matches!(&shown, Shown::Drawn(Some(Node::Card(_))));
        let body = self.render_luau_body(pane_id, (entry, part), shown, cx);
        let theme = &self.theme;
        if framed {
            return div()
                .debug_selector(move || format!("chat-luau-{part}"))
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(body)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(self.show_code_button(pane_id, key, false, cx)),
                )
                .into_any_element();
        }
        div()
            .debug_selector(move || format!("chat-luau-{part}"))
            .flex()
            .flex_col()
            .gap(px(10.))
            .min_w_0()
            .p(px(12.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(self.chat_small_text())
                    .text_color(rgb(theme.subtext()))
                    .child(
                        svg()
                            .flex_none()
                            .path("icons/plug.svg")
                            .size(px(12.))
                            .text_color(rgb(theme.subtext())),
                    )
                    .child(div().flex_1().min_w_0().child(fl!("chat-luau-title")))
                    .child(self.show_code_button(pane_id, key, false, cx)),
            )
            .child(body)
            .into_any_element()
    }

    pub(super) fn render_luau_body(
        &self,
        pane_id: &str,
        key: Key,
        shown: Shown,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let note = |text: String, color: u32| {
            div()
                .text_size(self.chat_small_text())
                .text_color(rgb(color))
                .child(text)
        };
        match shown {
            Shown::Starting => note(fl!("chat-luau-starting"), theme.muted).into_any_element(),
            Shown::Drawn(None) => div().into_any_element(),
            Shown::Drawn(Some(tree)) => {
                let painter = Painter {
                    view: self,
                    look: Look::Quiet,
                    theme,
                    name: CHAT_COMPONENT_TARGET,
                    pane: Some(pane_id),
                    component: Some(key),
                    size: self.chat_text_size(),
                    ring: None,
                };
                let id = format!("luau-{pane_id}-{}-{}", key.0.0, key.1);
                div()
                    .debug_selector(|| "chat-luau-view".into())
                    .min_w_0()
                    .child(painter.node(&tree, &id, Axis::Column, cx))
                    .into_any_element()
            }
            Shown::Failed(error) => div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(
                    note(
                        fl!("chat-luau-failed", error = safe_text(&error, MAX_ERROR)),
                        theme.ink(0xf38ba8),
                    )
                    .flex_1()
                    .min_w_0(),
                )
                .child(self.luau_restart_button(pane_id, key, cx))
                .into_any_element(),
            Shown::Paused => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(note(fl!("chat-luau-paused"), theme.muted).flex_1())
                .child(self.luau_restart_button(pane_id, key, cx))
                .into_any_element(),
        }
    }

    fn luau_restart_button(
        &self,
        pane_id: &str,
        key: Key,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane = pane_id.to_owned();
        self.rich_button("chat-luau-restart", fl!("chat-luau-restart"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(chat) = this.chats.pane(&pane) {
                    chat.widgets.luau.restart(key);
                }
                cx.notify();
            }))
    }

    /// Hands a control's message to the component at `key` in the chat in
    /// `pane_id`.
    pub(crate) fn send_to_component(
        &mut self,
        pane_id: &str,
        key: Key,
        msg: Data,
        _cx: &mut Context<Self>,
    ) {
        if let Some(chat) = self.chats.pane(pane_id) {
            chat.widgets.luau.send(key, msg);
        }
    }

    /// Applies what the chats' components did: messages whose components
    /// drew anew are measured again, and results go in message boxes.
    pub(crate) fn poll_chat_components(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        let mut results = Vec::new();
        for pane in self.chats.panes_mut() {
            let (drawn, sent) = pane.widgets.luau.poll();
            for entry in drawn {
                pane.remeasure(entry);
                changed = true;
            }
            let pane_id = &pane.target.pane_id;
            results.extend(sent.into_iter().map(|text| (pane_id.clone(), text)));
        }
        if changed {
            cx.notify();
        }
        for (pane_id, result) in results {
            self.add_chat_result(&pane_id, result, window, cx);
        }
    }
}
