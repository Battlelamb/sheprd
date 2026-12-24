//! The right sidebar's own chrome: the compact `Context` topbar with its
//! `Sections` toggle (the header's panel button closes the rail), the inline `Sections` visibility &
//! reset-order panel, and the calm empty state shown when opened on a fresh
//! chat.

use super::{
    chat_rail_badge,
    order::{is_hidden, toggle_hidden},
};
use crate::{SheprdWindow, chat::chats::ChatPane, config::corners, i18n::fl};
use gpui::{prelude::*, *};

impl SheprdWindow {
    pub(super) fn render_chat_rail_topbar(
        &self,
        chat: &ChatPane,
        visible_count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let active = theme.active;
        let pane_cust = chat.target.pane_id.clone();
        let customize_open = chat.rail_state.customize_open;
        let has_tabs =
            chat.rail_state.tabs.blank || !chat.session.transcript().rail_tabs.open.is_empty();
        let on_context = chat.rail_state.tabs.front == crate::chat::rail_tabs::Front::Context;

        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.))
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .child(self.render_chat_rail_tab_row(chat, visible_count, cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .children(self.render_chat_rail_closed_toggle(chat, cx))
                    .when(on_context, |row| {
                        row.child(
                            div()
                                .id("chat-rail-customize")
                                .debug_selector(|| "chat-rail-customize".into())
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(corners::SMALL))
                                .cursor_pointer()
                                .when(customize_open, |b| b.bg(rgb(active)))
                                .hover(move |b| b.bg(rgb(active)))
                                .text_size(small * 0.95)
                                .text_color(rgb(theme.subtext()))
                                .role(Role::Button)
                                .aria_label(fl!("chat-rail-sections"))
                                // Beside other tabs, a gear leaves them room.
                                .map(|button| {
                                    if has_tabs {
                                        button.child(
                                            svg()
                                                .path("icons/settings.svg")
                                                .size(px(12.))
                                                .text_color(rgb(theme.subtext())),
                                        )
                                    } else {
                                        button.child(fl!("chat-rail-sections"))
                                    }
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(pane) = this.chats.pane_mut(&pane_cust) {
                                        pane.rail_state.customize_open =
                                            !pane.rail_state.customize_open;
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    pub(super) fn render_chat_rail_customize(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let active = theme.active;
        let groups = [
            ("main_ci", fl!("chat-rail-main-ci-section")),
            ("pull_requests", fl!("chat-rail-pull-requests")),
            #[cfg(feature = "reviews")]
            ("greptile", fl!("reviews-rail-issues")),
            ("worktree", fl!("chat-rail-worktree-panels")),
            ("automations", fl!("chat-rail-automations")),
            ("agent", fl!("chat-rail-agent-panels")),
            ("plan", fl!("chat-rail-plan")),
            ("subagents", fl!("chat-rail-subagents")),
            ("shells", fl!("chat-rail-shells")),
            ("monitors", fl!("chat-rail-monitors")),
            ("tasks", fl!("chat-rail-tasks")),
            ("changed", fl!("chat-rail-changed")),
            ("shared", fl!("chat-rail-shared")),
        ];
        let pane_reset = chat.target.pane_id.clone();

        div()
            .debug_selector(|| "chat-rail-customize-panel".into())
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(4.))
            .px(px(10.))
            .py(px(8.))
            .bg(rgb(theme.surface))
            .border_b_1()
            .border_color(rgb(theme.active))
            .children(groups.into_iter().map(|(key, label)| {
                let shown = !is_hidden(&self.chat_rail_hidden, key);
                let key_owned = key.to_owned();
                div()
                    .id(SharedString::from(format!("chat-rail-vis-{key}")))
                    .debug_selector(move || format!("chat-rail-vis-{key}"))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(move |r| r.bg(rgb(active)))
                    .text_size(small)
                    .child(label)
                    .child(crate::toggles::switch(theme, 15., shown))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        toggle_hidden(&mut this.chat_rail_hidden, &key_owned);
                        this.save_chrome();
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .mt(px(4.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(rgb(theme.active))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .text_size(small * 0.9)
                    .text_color(rgb(theme.muted))
                    .child(div().min_w_0().truncate().child(fl!("chat-rail-drag-hint")))
                    .child(
                        div()
                            .id("chat-rail-reset-order")
                            .debug_selector(|| "chat-rail-reset-order".into())
                            .flex_none()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(corners::SMALL))
                            .cursor_pointer()
                            .hover(move |b| b.bg(rgb(active)))
                            .text_color(rgb(theme.primary()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(fl!("chat-rail-reset-order"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.chat_rail_order.clear();
                                this.chat_rail_hidden.clear();
                                if let Some(pane) = this.chats.pane_mut(&pane_reset) {
                                    pane.rail_state.customize_open = false;
                                }
                                this.save_chrome();
                                cx.notify();
                            })),
                    ),
            )
    }

    /// A rail with nothing to show: what appears here, and, while the chat
    /// can have agent tabs and has none, how to add one.
    pub(super) fn render_chat_rail_empty(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        div()
            .debug_selector(|| "chat-rail-empty".into())
            .mt(px(8.))
            .p(px(14.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(small)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.foreground))
                    .child(fl!("chat-rail-empty-title")),
            )
            .child(
                div()
                    .text_size(small * 0.95)
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-rail-empty-body")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .pt(px(2.))
                    .child(chat_rail_badge(
                        fl!("chat-rail-pull-requests"),
                        rgb(theme.muted),
                        small * 0.88,
                    ))
                    .child(chat_rail_badge(
                        fl!("chat-rail-worktree-panels"),
                        rgb(theme.muted),
                        small * 0.88,
                    ))
                    .child(chat_rail_badge(
                        fl!("chat-rail-automations"),
                        rgb(theme.muted),
                        small * 0.88,
                    ))
                    .child(chat_rail_badge(
                        fl!("chat-rail-agent-panels"),
                        rgb(theme.muted),
                        small * 0.88,
                    ))
                    .child(chat_rail_badge(
                        fl!("chat-rail-shells"),
                        rgb(theme.muted),
                        small * 0.88,
                    ))
                    .child(chat_rail_badge(
                        fl!("chat-rail-changed"),
                        rgb(theme.muted),
                        small * 0.88,
                    )),
            )
            .children(self.render_chat_rail_no_tabs(chat, cx))
    }

    fn render_chat_rail_no_tabs(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Option<Div> {
        let transcript = chat.session.transcript();
        // Only Sheprd's own chat program writes tabs.
        if transcript.service.is_some()
            || !transcript.rail_tabs.open.is_empty()
            || chat.rail_state.tabs.blank
        {
            return None;
        }
        let theme = &self.theme;
        let small = self.chat_small_text();
        let active = theme.active;
        let pane = chat.target.pane_id.clone();
        let agent = transcript.agent.clone();
        Some(
            div()
                .mt(px(6.))
                .pt(px(8.))
                .border_t_1()
                .border_color(rgb(theme.active))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(small * 0.95)
                        .text_color(rgb(theme.muted))
                        .child(fl!("chat-rail-empty-tabs", agent = agent)),
                )
                .child(
                    div()
                        .id("chat-rail-empty-add-tab")
                        .debug_selector(|| "chat-rail-empty-add-tab".into())
                        .role(Role::Button)
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(corners::SMALL))
                        .border_1()
                        .border_color(rgb(active))
                        .cursor_pointer()
                        .hover(move |b| b.bg(rgb(active)))
                        .text_size(small * 0.95)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme.primary()))
                        .child(fl!("chat-rail-tabs-new"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.add_rail_tab(&pane, cx);
                        })),
                ),
        )
    }
}
