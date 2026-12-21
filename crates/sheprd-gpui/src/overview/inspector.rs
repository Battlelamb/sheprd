//! The bottom Peek Drawer under the Overview's list: shows the clicked row's
//! one-line breadcrumb, blocked prompt or live pane output, queued replies,
//! and an inline reply composer alongside Snooze, Settle, and Open — without
//! stealing horizontal space from the table or hiding the top Fleet Strip.
//!
//! Arrow keys step through the list, Return opens the inspected row, `/`
//! focuses the filter field, and Escape closes the host popover or drawer.

use super::{
    Row, Sections, State, excerpt, presets,
    row::{Shelf, disc, place_parts, restore_action},
    selection::Pick,
    view::{Frame, pill, pr_chip},
};
use crate::{
    SheprdWindow,
    config::{corners, mix},
    devices_overview::Look,
    i18n::fl,
    motion,
    sidebar::ActivityPanel,
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;

/// Full height of the bottom peek drawer.
const HEIGHT: f32 = 172.;
/// Pane lines shown in the drawer.
const OUTPUT_LINES: usize = 8;

impl SheprdWindow {
    /// Whether the peek drawer shows `row`.
    pub(super) fn overview_inspects(&self, row: &Row) -> bool {
        self.overview.inspector.is_open() && self.overview.inspected.as_ref() == Some(&row.pick())
    }

    pub(super) fn inspect_overview_row(&mut self, row: &Row, cx: &mut Context<Self>) {
        self.overview.menu = None;
        self.overview.inspector_menu = false;
        self.overview.host_popover = None;
        let pick = row.pick();
        let switched = self.overview.inspected.as_ref() != Some(&pick);
        if switched
            && matches!(
                self.overview.inline_reply_owner,
                Some(super::InlineReplyOwner::Drawer(_))
            )
        {
            self.clear_inline_overview_reply(cx);
        }
        self.overview.inspected = Some(pick.clone());
        if self.overview.inline_reply_owner.is_none() && row.reply_pane().is_some() {
            self.overview.inline_reply_owner = Some(super::InlineReplyOwner::Drawer(pick));
        }
        self.overview.inspector.set(true, motion::now(), false);
        self.refresh_overview_output(cx);
        cx.notify();
    }

    pub(super) fn close_overview_inspector(&mut self, cx: &mut Context<Self>) {
        if !self.overview.inspector.is_open() {
            return;
        }
        self.overview.inspector.set(false, motion::now(), false);
        self.overview.inspector_menu = false;
        if matches!(
            self.overview.inline_reply_owner,
            Some(super::InlineReplyOwner::Drawer(_))
        ) {
            self.clear_inline_overview_reply(cx);
        }
        cx.notify();
    }

    /// Moves the peek drawer to the row below, or above, in the exact order
    /// the active view (List or Board) draws them; with none inspected, to the
    /// first or last. `waiting` stops only at agents waiting on the user.
    fn step_overview_inspector(&mut self, down: bool, waiting: bool, cx: &mut Context<Self>) {
        let sections = self.overview_page_sections(cx);
        let order = self.overview_displayed_active(&sections);
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let current = self
            .overview
            .inspected
            .as_ref()
            .filter(|_| self.overview.inspector.is_open())
            .and_then(|pick| order.iter().position(|row| row.pick() == *pick));
        let stops = |at: &usize| !waiting || order[*at].state == State::Blocked;
        let next = match (current, down) {
            (None, true) => (0..=last).find(stops),
            (None, false) => (0..=last).rev().find(stops),
            (Some(at), true) => (at + 1..=last).find(stops),
            (Some(at), false) => (0..at).rev().find(stops),
        };
        if let Some(row) = next.map(|at| order[at].clone()) {
            self.inspect_overview_row(&row, cx);
        }
    }

    /// The page's keys, while its section has focus and no dialog is open.
    pub(crate) fn overview_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.overview.reply_to.is_empty() {
            return;
        }
        if self.overview.search.read(cx).focus.is_focused(window) {
            if !event.keystroke.modifiers.modified() && event.keystroke.key == "escape" {
                if !self.overview.search_words.is_empty() {
                    self.overview.search.update(cx, |input, cx| input.clear(cx));
                }
                self.focus_activity_section(window, cx);
                cx.stop_propagation();
            }
            return;
        }
        if self.overview.inline_reply.read(cx).focus.is_focused(window) {
            if !event.keystroke.modifiers.modified() {
                match event.keystroke.key.as_str() {
                    "enter" => {
                        let sections = self.overview_page_sections(cx);
                        let target = self.overview.inline_reply_owner.as_ref().and_then(|owner| {
                            sections
                                .active(true)
                                .find(|row| row.pick() == *owner.pick())
                                .cloned()
                        });
                        if let Some(row) = target {
                            self.submit_inline_overview_reply(&row, window, cx);
                        }
                        cx.stop_propagation();
                    }
                    "escape" => {
                        self.clear_inline_overview_reply(cx);
                        self.focus_activity_section(window, cx);
                        cx.notify();
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }
            return;
        }
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "/" => {
                let focus = self.overview.search.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
            // Held, it repeats: one long press must not take back every
            // answer, then close the drawer.
            "escape" if event.is_held => {}
            // Before anything it could close: there is only a moment for it.
            "escape" if self.undo_overview_answer(None, cx) => {}
            "escape" if self.overview.host_popover.is_some() => {
                self.overview.host_popover = None;
                cx.notify();
            }
            "escape" if self.overview.inspector.is_open() => self.close_overview_inspector(cx),
            "down" => self.step_overview_inspector(true, false, cx),
            "up" => self.step_overview_inspector(false, false, cx),
            "j" => self.step_overview_inspector(true, true, cx),
            "k" => self.step_overview_inspector(false, true, cx),
            // A held key repeats: it must not answer what comes up next.
            key if !event.is_held
                && self.overview.inspector.is_open()
                && self.answer_inspected_row(key, window, cx) => {}
            "enter" if self.overview.inspector.is_open() => {
                let sections = self.overview_page_sections(cx);
                let Some(row) = self.inspected_row(&sections).map(|(row, _)| row.clone()) else {
                    return;
                };
                self.open_overview_row(&row, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The row the peek drawer shows, and where it is listed.
    pub(super) fn inspected_row<'a>(&self, sections: &'a Sections) -> Option<(&'a Row, Shelf)> {
        let pick = self.overview.inspected.as_ref()?;
        sections
            .active(true)
            .map(|row| (row, Shelf::Active))
            .chain(
                sections
                    .snoozed
                    .iter()
                    .map(|(row, until)| (row, Shelf::Snoozed(*until))),
            )
            .chain(sections.settled.iter().map(|row| (row, Shelf::Settled)))
            .find(|(row, _)| row.pick() == *pick)
    }

    /// Reads the end of the inspected agent's pane from what the window
    /// holds, as a blocked row's excerpt is read.
    pub(super) fn refresh_overview_output(&mut self, cx: &mut Context<Self>) {
        let output = self.overview_output_now();
        if output != self.overview.output {
            self.overview.output = output;
            cx.notify();
        }
    }

    fn overview_output_now(&self) -> Option<excerpt::Excerpt> {
        if self.activity_section() != Some(ActivityPanel::Overview)
            || !self.overview.inspector.is_open()
        {
            return None;
        }
        let Some(Pick::Pane { endpoint, pane }) = &self.overview.inspected else {
            return None;
        };
        let (index, host) = self
            .endpoints
            .iter()
            .enumerate()
            .find(|(_, host)| host.id == *endpoint)?;
        let live = if index == self.selected_endpoint {
            &self.live
        } else {
            &host.live
        };
        let boot = live.snapshot.as_deref()?.boot_id.as_str();
        let since = self.overview.since.get(endpoint, pane);
        let lines = excerpt::of_pane_lines(
            live.surface.as_ref(),
            &host.last_seen,
            boot,
            pane,
            since,
            OUTPUT_LINES,
        )?;
        Some(excerpt::Excerpt {
            endpoint: endpoint.clone(),
            pane: pane.clone(),
            lines,
        })
    }

    /// The slim bottom peek drawer, while a row is inspected or sliding away.
    pub(super) fn render_overview_inspector(
        &self,
        frame: &Frame,
        sections: &Sections,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let toggle = self.overview.inspector;
        let now = motion::now();
        let moving = !cfg!(test) && toggle.moving(now);
        if !toggle.is_open() && !moving {
            return None;
        }
        let (row, shelf) = self.inspected_row(sections)?;
        if moving {
            window.request_animation_frame();
        }
        let shown = if cfg!(test) { 1. } else { toggle.shown(now) };
        let look = &frame.look;
        let theme = look.theme;

        let body = div()
            .id("overview-inspector-body")
            .flex_1()
            .min_h_0()
            .px_3()
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .overflow_y_scroll()
            .opacity(shown)
            .children(self.inspector_asks(look, row, cx))
            // A failed row's reason is what it asks; saying it again under
            // it only repeats it.
            .when(row.state != State::Failed, |body| {
                body.child(self.inspector_doing(frame, row, shelf))
            })
            .children(self.inspector_output(look, row))
            .children(self.inspector_replies(look, row, cx));

        Some(
            div()
                .debug_selector(|| "overview-inspector".into())
                .flex_none()
                .w_full()
                .h(px(HEIGHT * shown))
                .overflow_hidden()
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(rgb(theme.active))
                .bg(rgb(theme.surface))
                .child(self.inspector_head(frame, row, shelf, cx))
                .child(body)
                .child(self.inspector_foot(look, row, shelf, window, cx))
                .into_any_element(),
        )
    }

    /// Compact 30px drawer header: state disc, title, 1-line breadcrumb
    /// (`overview-inspector-where`), PR chip, elapsed time, and close button.
    fn inspector_head(
        &self,
        frame: &Frame,
        row: &Row,
        shelf: Shelf,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &frame.look;
        let theme = look.theme;
        let drift = row
            .place
            .ahead_behind
            .filter(|(ahead, behind)| *ahead > 0 || *behind > 0)
            .map(|(ahead, behind)| fl!("overview-inspector-drift", ahead = ahead, behind = behind));
        let since = row
            .since
            .map(|since| presets::elapsed(since, frame.now))
            .unwrap_or_default();
        let state_label = match shelf {
            Shelf::Snoozed(_) => fl!("overview-snoozed"),
            Shelf::Settled => fl!("overview-settled"),
            _ => match row.state {
                State::Blocked | State::Failed => fl!("overview-needs-you"),
                State::Working => fl!("overview-working"),
                State::Done => fl!("overview-ready-for-review"),
                State::Idle => fl!("overview-idle"),
            },
        };

        div()
            .flex_none()
            .h(px(30.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.background))
            .child(disc(look, row))
            .child(
                div()
                    .debug_selector(|| "overview-inspector-title".into())
                    .flex_none()
                    .max_w(px(300.))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(row.title.clone()),
            )
            .child(
                div()
                    .debug_selector(|| "overview-inspector-where".into())
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(look.small())
                    .child(place_parts(look, row, true))
                    .when_some(drift, |where_bar, drift| {
                        where_bar.child(look.mono(drift).flex_none())
                    }),
            )
            .when_some(row.pr, |head, pr| head.child(pr_chip(look, pr)))
            .child(
                div()
                    .flex_none()
                    .text_size(look.small())
                    .text_color(rgb(theme.muted))
                    .child(if since.is_empty() {
                        state_label
                    } else {
                        format!("{state_label} · {since}")
                    }),
            )
            .child(
                div()
                    .id("overview-inspector-close")
                    .debug_selector(|| "overview-inspector-close".into())
                    .size(px(22.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
                    .child(crate::icons::icon("icons/close.svg", 11., theme.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_overview_inspector(cx);
                    })),
            )
    }

    /// What a blocked agent asks, or why a run failed.
    fn inspector_asks(&self, look: &Look, row: &Row, cx: &mut Context<Self>) -> Option<Div> {
        if let Some(asks) = self.overview_drawer_request(look, row, cx) {
            return Some(asks);
        }
        let theme = look.theme;
        let lines: Vec<String> = match row.state {
            State::Blocked => self.overview_excerpt(row)?.clone(),
            State::Failed => vec![row.detail.clone()],
            _ => return None,
        };
        let blocked = look.status(AgentStatus::Blocked);
        Some(
            div()
                .debug_selector(|| "overview-inspector-asks".into())
                .px(px(8.))
                .py(px(6.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .rounded(px(corners::SMALL))
                .border_1()
                .border_color(rgb(mix(theme.background, blocked, 35)))
                .bg(rgb(mix(theme.background, blocked, 8)))
                .children(lines.into_iter().map(|line| {
                    look.mono(line)
                        .whitespace_normal()
                        .text_color(rgb(theme.foreground))
                })),
        )
    }

    /// The replies queued for the agent, which can be cancelled here too.
    fn inspector_replies(&self, look: &Look, row: &Row, cx: &mut Context<Self>) -> Option<Div> {
        let notes = self.overview_reply_notes(look, row, cx)?;
        Some(div().flex().flex_col().gap_1().child(notes))
    }

    fn inspector_doing(&self, frame: &Frame, row: &Row, shelf: Shelf) -> Div {
        let look = &frame.look;
        let theme = look.theme;
        let text = match shelf {
            Shelf::Snoozed(until) => {
                fl!("overview-wakes", time = presets::wakes(until, &frame.local))
            }
            _ => super::row::doing(row),
        };
        div()
            .debug_selector(|| "overview-inspector-doing".into())
            .text_size(look.small())
            .text_color(rgb(theme.subtext()))
            .truncate()
            .child(text)
    }

    fn inspector_output(&self, look: &Look, row: &Row) -> Option<Div> {
        let theme = look.theme;
        if row.state == State::Blocked && self.overview_excerpt(row).is_some() {
            return None;
        }
        let (endpoint, pane) = row.reply_pane()?;
        let output = self
            .overview
            .output
            .as_ref()
            .filter(|output| output.endpoint == endpoint && output.pane == pane)?;
        Some(
            div()
                .debug_selector(|| "overview-inspector-output".into())
                .px(px(8.))
                .py(px(6.))
                .flex()
                .flex_col()
                .rounded(px(corners::SMALL))
                .border_1()
                .border_color(rgb(theme.active))
                .bg(rgb(theme.background))
                .children(output.lines.iter().map(|line| {
                    look.mono(line.clone())
                        .text_color(rgb(theme.subtext()))
                        .truncate()
                })),
        )
    }

    /// Compact drawer footer: inline quick-reply field + Reply/Send, Snooze,
    /// Settle, and primary Open button.
    fn inspector_foot(
        &self,
        look: &Look,
        row: &Row,
        shelf: Shelf,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let (open, snooze, settle) = (row.clone(), row.clone(), (row.key.clone(), row.state));
        let mut foot = div()
            .w_full()
            .flex_none()
            .px_3()
            .py(px(6.))
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(rgb(theme.active));

        if shelf != Shelf::Active {
            return foot
                .child(div().flex_1())
                .child(restore_action(
                    "inspector",
                    shelf,
                    row.key.clone(),
                    look,
                    cx,
                ))
                .child(open_button(look, open, cx));
        }

        if row.reply_pane().is_some() {
            let reply_inline_row = row.clone();
            let reply_modal_row = row.clone();
            let drawer_owner = super::InlineReplyOwner::Drawer(row.pick());
            let using_drawer_input =
                self.overview.inline_reply_owner.as_ref() == Some(&drawer_owner);
            if using_drawer_input {
                self.overview.inline_reply.update(cx, |input, cx| {
                    input.set_appearance(look.ui.clone(), theme.clone(), cx);
                });
            }
            let focused =
                using_drawer_input && self.overview.inline_reply.read(cx).focus.is_focused(window);
            let has_text =
                using_drawer_input && !self.overview.inline_reply.read(cx).text().trim().is_empty();
            let click_owner = drawer_owner.clone();
            let submit_owner = drawer_owner;

            foot = foot
                .child(
                    div()
                        .id("overview-inspector-inline-input")
                        .debug_selector(|| "overview-inspector-inline-input".into())
                        .flex_1()
                        .min_w(px(140.))
                        .h(px(24.))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded(px(corners::SMALL))
                        .border_1()
                        .border_color(rgb(if focused {
                            theme.primary()
                        } else {
                            theme.active
                        }))
                        .bg(rgb(theme.background))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_inline_overview_reply(click_owner.clone(), window, cx);
                            }),
                        )
                        .when(using_drawer_input, |field| {
                            field.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.overview.inline_reply.clone()),
                            )
                        })
                        .when(!using_drawer_input, |field| {
                            field.child(
                                div()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.muted))
                                    .child(fl!("overview-inline-when-free")),
                            )
                        }),
                )
                .child(
                    pill(
                        "overview-inspector-reply".into(),
                        "icons/pencil.svg",
                        if has_text && row.state == State::Blocked {
                            fl!("overview-inline-queue")
                        } else if has_text {
                            fl!("overview-inline-reply-send")
                        } else {
                            fl!("overview-reply")
                        },
                        look,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if this.overview.inline_reply_owner.as_ref() == Some(&submit_owner)
                            && !this.overview.inline_reply.read(cx).text().trim().is_empty()
                        {
                            this.submit_inline_overview_reply(&reply_inline_row, window, cx);
                        } else {
                            this.open_overview_reply(vec![reply_modal_row.clone()], window, cx);
                        }
                    })),
                );
        } else {
            foot = foot.child(div().flex_1());
        }

        foot.child(
            div()
                .relative()
                .child(
                    pill(
                        "overview-inspector-snooze".into(),
                        "icons/coffee.svg",
                        fl!("overview-snooze"),
                        look,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.overview.inspector_menu = !this.overview.inspector_menu;
                        cx.notify();
                    })),
                )
                .when(self.overview.inspector_menu, |button| {
                    button.child(
                        deferred(
                            div()
                                .absolute()
                                .bottom(px(28.))
                                .right_0()
                                .child(motion::pop_in(
                                    self.snooze_menu(
                                        vec![(snooze.key.clone(), snooze.state)],
                                        look,
                                        cx,
                                    ),
                                    "overview-inspector-snooze-menu",
                                )),
                        )
                        .with_priority(1),
                    )
                }),
        )
        .child(
            pill(
                "overview-inspector-settle".into(),
                "icons/check.svg",
                fl!("overview-settle"),
                look,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let (key, state) = &settle;
                this.mark_overview_row(cx, |marks| marks.settle(key, *state));
            })),
        )
        .child(open_button(look, open, cx))
    }
}

fn open_button(look: &Look, open: Row, cx: &mut Context<SheprdWindow>) -> Stateful<Div> {
    let theme = look.theme;
    div()
        .id("overview-inspector-open")
        .debug_selector(|| "overview-inspector-open".into())
        .flex_none()
        .h(px(24.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(corners::CONTROL))
        .cursor_pointer()
        .bg(rgb(theme.primary()))
        .text_color(rgb(theme.text_on(theme.primary())))
        .text_size(look.small())
        .font_weight(FontWeight::SEMIBOLD)
        .child(fl!("overview-open"))
        .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.open_overview_row(&open, window, cx);
        }))
}
