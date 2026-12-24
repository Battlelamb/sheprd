//! The agent's tabs in the rail (`crate::chat::rail_tabs`): the tab row at
//! the top, with Context first and **+** last, the bar saying the agent shows
//! what the person asks for here, the closed tabs to reopen, the close to undo, and the body
//! of the tab in front.

use std::time::Instant;

use super::chat_rail_badge;
use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        rail_tabs::{self, Front, UNDO},
    },
    config::corners,
    i18n::fl,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Command, RailTab};

/// The widest an agent tab's label grows before it is cut.
const MAX_TAB: f32 = 112.;
/// The narrowest an agent tab gets when the row is full.
const MIN_TAB: f32 = 56.;
/// The side of a tab's **✕**.
const CLOSE: f32 = 16.;

impl SheprdWindow {
    /// Context, the agent's tabs, the empty tab, and **+**.
    pub(super) fn render_chat_rail_tab_row(
        &self,
        chat: &ChatPane,
        visible_count: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let tabs = &chat.session.transcript().rail_tabs;
        let ui = &chat.rail_state.tabs;
        let pane = chat.target.pane_id.clone();
        let context = self
            .rail_tab_chip("chat-rail-tab-context", ui.front == Front::Context, cx)
            .child(fl!("chat-rail-context"))
            .when(visible_count > 0, |chip| {
                chip.child(chat_rail_badge(
                    visible_count.to_string(),
                    rgb(theme.muted),
                    small * 0.9,
                ))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(chat) = this.chats.pane_mut(&pane) {
                    chat.rail_state.tabs.front = Front::Context;
                }
                cx.notify();
            }));
        let agent_tabs: Vec<_> = tabs
            .open
            .iter()
            .map(|tab| self.render_rail_tab(chat, tab, cx))
            .collect();
        let blank = ui.blank.then(|| self.render_rail_blank_tab(chat, cx));
        // Only Sheprd's own chat program writes tabs: T3 Code threads cannot.
        let add = chat
            .session
            .transcript()
            .service
            .is_none()
            .then(|| self.render_rail_tab_add(chat, cx).flex_none());
        // The tabs scroll between Context and +, so both stay in reach
        // however narrow the rail is, and follow the one in front.
        ui.follow(tabs);
        let scroller = div()
            .id("chat-rail-tabs-scroll")
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .overflow_x_scroll()
            .track_scroll(&ui.scroll)
            .children(agent_tabs)
            .children(blank);
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .overflow_hidden()
            .child(context.flex_none())
            .child(scroller)
            .children(add)
    }

    /// The **▾** that lists closed tabs, when there are any.
    pub(super) fn render_chat_rail_closed_toggle(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let closed = chat.session.transcript().rail_tabs.closed.len();
        let open = chat.rail_state.tabs.closed_open;
        let pane = chat.target.pane_id.clone();
        (closed > 0).then(|| {
            self.rail_tab_chip("chat-rail-tabs-closed", open, cx)
                .role(Role::Button)
                .aria_label(fl!("chat-rail-tabs-recent"))
                .child(format!("{closed} ▾"))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    if let Some(chat) = this.chats.pane_mut(&pane) {
                        chat.rail_state.tabs.closed_open = !chat.rail_state.tabs.closed_open;
                    }
                    cx.notify();
                }))
        })
    }

    /// What shows under the tab row: the bar saying the agent shows results
    /// in tabs, the closed tabs when listed, and the close to undo.
    pub(super) fn render_chat_rail_tab_notes(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let tabs = &chat.session.transcript().rail_tabs;
        let ui = &chat.rail_state.tabs;
        let mut notes = Vec::new();
        // The empty tab already says what to do with it.
        if tabs.on && ui.front != Front::Blank {
            notes.push(self.render_rail_tabs_mode(chat, cx).into_any_element());
        }
        if ui.closed_open && !tabs.closed.is_empty() {
            notes.push(self.render_rail_closed_list(chat, cx).into_any_element());
        }
        let undo = ui
            .undoable(Instant::now())
            .and_then(|id| tabs.closed.iter().find(|tab| tab.id == id));
        if let Some(tab) = undo {
            notes.push(self.render_rail_undo(chat, tab, cx).into_any_element());
        }
        notes
    }

    /// The tab in front's body, or `None` when the Context is in front.
    pub(super) fn render_chat_rail_tab_body(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = &self.theme;
        let note = |text: String| {
            div()
                .text_size(self.chat_small_text())
                .text_color(rgb(theme.muted))
                .child(text)
                .into_any_element()
        };
        match &chat.rail_state.tabs.front {
            Front::Context => None,
            Front::Blank => Some(self.render_rail_blank_body(chat).into_any_element()),
            Front::Tab(id) => {
                let tab = chat
                    .session
                    .transcript()
                    .rail_tabs
                    .open
                    .iter()
                    .find(|tab| tab.id == *id)?;
                let sources = chat.session.loaded_tabs();
                let Some(source) = sources.get(tab) else {
                    let text = if sources.failed(tab) {
                        fl!("chat-rail-tabs-missing")
                    } else {
                        fl!("chat-rail-tabs-loading")
                    };
                    return Some(note(text));
                };
                let key = rail_tabs::key(&tab.id);
                let shown = chat.widgets.luau.show(key, source);
                let pane = &chat.target.pane_id;
                Some(self.render_luau_body(pane, key, shown, cx))
            }
        }
    }

    /// One agent tab: a dot while it holds a version not seen, its title,
    /// and its close button.
    fn render_rail_tab(&self, chat: &ChatPane, tab: &RailTab, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let ui = &chat.rail_state.tabs;
        let front = ui.front == Front::Tab(tab.id.clone());
        let pane = chat.target.pane_id.clone();
        let shown = tab.clone();
        let chip = self
            .rail_tab_chip(format!("chat-rail-tab-{}", tab.id), front, cx)
            // Tabs give up width before Context and + do, down to a sliver.
            .flex_shrink(1.)
            .min_w(px(MIN_TAB))
            .max_w(px(MAX_TAB))
            .when(ui.unseen(tab), |chip| {
                chip.child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(rgb(theme.primary())),
                )
            })
            .child(div().min_w_0().truncate().child(tab.title.clone()))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if let Some(chat) = this.chats.pane_mut(&pane) {
                    chat.rail_state.tabs.show(&shown);
                    chat.flush_tab_source();
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_shrink(1.)
            .min_w(px(if front { MIN_TAB + CLOSE } else { MIN_TAB }))
            .items_center()
            .child(chip)
            .when(front, |row| {
                row.child(self.render_rail_tab_close(chat, tab, cx))
            })
    }

    /// The empty tab's chip, with its close button while in front.
    fn render_rail_blank_tab(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Div {
        let front = chat.rail_state.tabs.front == Front::Blank;
        let pane = chat.target.pane_id.clone();
        let chip = self
            .rail_tab_chip("chat-rail-tab-blank", front, cx)
            .child(div().truncate().child(fl!("chat-rail-tabs-new")))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.add_rail_tab(&pane, cx);
            }));
        let close = front.then(|| {
            let pane = chat.target.pane_id.clone();
            self.rail_tab_close_button(
                "chat-rail-tab-close-blank".into(),
                fl!("chat-rail-tabs-close", title = fl!("chat-rail-tabs-new")),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.close_blank_rail_tab(&pane, cx);
            }))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .child(chip)
            .children(close)
    }

    /// What the empty tab says: the person asks the agent for its content.
    fn render_rail_blank_body(&self, chat: &ChatPane) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let agent = chat.session.transcript().agent.clone();
        div()
            .debug_selector(|| "chat-rail-tab-blank-empty".into())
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
                    .child(fl!("chat-rail-tabs-blank-title")),
            )
            .child(
                div()
                    .text_size(small * 0.95)
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-rail-tabs-blank-body", agent = agent)),
            )
    }

    fn render_rail_tab_close(
        &self,
        chat: &ChatPane,
        tab: &RailTab,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pane = chat.target.pane_id.clone();
        let id = tab.id.clone();
        self.rail_tab_close_button(
            format!("chat-rail-tab-close-{}", tab.id),
            fl!("chat-rail-tabs-close", title = tab.title.clone()),
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.close_rail_tab(&pane, &id, cx);
        }))
    }

    /// A tab's **✕**, never passing its press on.
    fn rail_tab_close_button(&self, selector: String, label: String) -> Stateful<Div> {
        let text = self.theme.subtext();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .size(px(CLOSE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(corners::SMALL))
            .cursor_pointer()
            .hover(move |s| s.bg(rgba((text << 8) | 0x24)))
            .child(
                svg()
                    .path("icons/close.svg")
                    .size(px(10.))
                    .text_color(rgb(text)),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// **+**: opens an empty tab.
    fn render_rail_tab_add(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let on = chat.session.transcript().rail_tabs.on;
        let pane = chat.target.pane_id.clone();
        let color = if on { theme.primary() } else { theme.subtext() };
        self.rail_tab_chip("chat-rail-tab-add", false, cx)
            .role(Role::Button)
            .aria_label(fl!("chat-rail-tabs-add"))
            .text_color(rgb(color))
            .child("+")
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.add_rail_tab(&pane, cx);
            }))
    }

    fn render_rail_tabs_mode(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let agent = chat.session.transcript().agent.clone();
        let pane = chat.target.pane_id.clone();
        let off = self
            .rail_tab_chip("chat-rail-tabs-off", false, cx)
            .role(Role::Button)
            .child(fl!("chat-rail-tabs-off"))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.turn_rail_tabs_off(&pane, cx);
            }));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.primary()).opacity(0.08))
            .text_size(small * 0.95)
            .text_color(rgb(theme.subtext()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(fl!("chat-rail-tabs-mode", agent = agent)),
            )
            .child(off)
    }

    fn render_rail_closed_list(&self, chat: &ChatPane, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let rows = chat
            .session
            .transcript()
            .rail_tabs
            .closed
            .iter()
            .map(|tab| {
                let pane = chat.target.pane_id.clone();
                let id = tab.id.clone();
                self.rail_tab_chip(format!("chat-rail-tab-reopen-{}", tab.id), false, cx)
                    .role(Role::Button)
                    .aria_label(fl!("chat-rail-tabs-reopen", title = tab.title.clone()))
                    .w_full()
                    .child(div().flex_1().min_w_0().truncate().child(tab.title.clone()))
                    .child(
                        div()
                            .text_color(rgb(theme.muted))
                            .child(fl!("chat-rail-tabs-reopen-short")),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.reopen_rail_tab(&pane, &id, cx);
                    }))
            });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(2.))
            .px(px(8.))
            .py(px(6.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .child(
                div()
                    .px(px(6.))
                    .text_size(small * 0.9)
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-rail-tabs-recent")),
            )
            .children(rows)
    }

    fn render_rail_undo(&self, chat: &ChatPane, tab: &RailTab, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let pane = chat.target.pane_id.clone();
        let id = tab.id.clone();
        let undo = self
            .rail_tab_chip("chat-rail-tab-undo", false, cx)
            .role(Role::Button)
            .text_color(rgb(theme.primary()))
            .child(fl!("chat-rail-tabs-undo"))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.reopen_rail_tab(&pane, &id, cx);
            }));
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(4.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .text_size(small * 0.95)
            .text_color(rgb(theme.subtext()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(fl!("chat-rail-tabs-closed", title = tab.title.clone())),
            )
            .child(undo)
    }

    /// A tab-shaped button: tinted while `front`, never passing its press on.
    fn rail_tab_chip(
        &self,
        id: impl Into<SharedString>,
        front: bool,
        _cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let active = theme.active;
        let id: SharedString = id.into();
        let selector = id.clone();
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(corners::SMALL))
            .cursor_pointer()
            .text_size(self.chat_small_text())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if front { theme.foreground } else { theme.muted }))
            .when(front, |chip| chip.bg(rgb(active)))
            .hover(move |chip| chip.bg(rgb(active)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// **+**: an empty tab, and the tabs turned on so what the person asks
    /// for next lands there. Nothing is sent to the agent.
    pub(crate) fn add_rail_tab(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.pane_mut(pane_id) else {
            return;
        };
        chat.rail_state.pinned_open = true;
        let open = chat.rail_state.tabs.blank;
        if open {
            chat.rail_state.tabs.show_blank();
        }
        // Another client may have turned the tabs off under the empty one.
        if !open || !chat.session.transcript().rail_tabs.on {
            match chat.send(Command::SetRailTabs { on: true }) {
                Ok(id) => chat.rail_state.tabs.add_blank(id),
                Err(error) => {
                    chat.error = Some(crate::i18n::errors::Localize::localize(&error));
                }
            }
        }
        cx.notify();
    }

    /// Turns the tabs off, which closes the empty tab too.
    fn turn_rail_tabs_off(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chats.pane_mut(pane_id) {
            chat.rail_state.tabs.close_blank();
        }
        self.chat_send(pane_id, Command::SetRailTabs { on: false }, cx);
        cx.notify();
    }

    /// Closes the empty tab; with no agent tab left, the tabs turn off.
    fn close_blank_rail_tab(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.pane_mut(pane_id) else {
            return;
        };
        chat.rail_state.tabs.close_blank();
        if chat.session.transcript().rail_tabs.open.is_empty() {
            self.chat_send(pane_id, Command::SetRailTabs { on: false }, cx);
        }
        cx.notify();
    }

    /// Closes `id` and offers to undo it for a few seconds.
    pub(crate) fn close_rail_tab(&mut self, pane_id: &str, id: &str, cx: &mut Context<Self>) {
        let mut blank = false;
        if let Some(chat) = self.chats.pane_mut(pane_id) {
            chat.rail_state.tabs.closed(id, Instant::now());
            blank = chat.rail_state.tabs.blank;
        }
        self.chat_send(pane_id, Command::CloseRailTab { id: id.to_owned() }, cx);
        // Closing the last agent tab turns the tabs off, but the empty one
        // still waits for what the person asks.
        if blank {
            self.chat_send(pane_id, Command::SetRailTabs { on: true }, cx);
        }
        // Draw again once the undo has run out.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Opens the closed tab `id` again and brings it to the front.
    pub(crate) fn reopen_rail_tab(&mut self, pane_id: &str, id: &str, cx: &mut Context<Self>) {
        if let Some(chat) = self.chats.pane_mut(pane_id) {
            chat.rail_state.tabs.reopening(id);
        }
        self.chat_send(pane_id, Command::ReopenRailTab { id: id.to_owned() }, cx);
    }
}
