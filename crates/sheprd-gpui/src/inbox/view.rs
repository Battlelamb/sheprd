//! How the panel draws: the agents on the left, the chosen one on the right.
// i18n: migrated

use super::{
    items::{Item, Kind},
    panel::{Panel, Style, answered},
};
use crate::{
    agent_answers::Outbox,
    config::{corners, mix},
    fonts::StyledFont,
    i18n::fl,
    icons::{AgentIcon, icon},
    overview::elapsed,
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;
use std::time::{Instant, SystemTime};

const LIST_WIDTH: f32 = 180.;

impl Item {
    /// What can be chosen for it, in order, each with a number key.
    pub(super) fn choices(&self) -> Vec<String> {
        match &self.kind {
            Kind::Asks(request) if !request.answers.is_empty() => request
                .answers
                .iter()
                .map(|answer| answer.label.clone())
                .collect(),
            Kind::Asks(_) | Kind::Waits { chat: true } => vec![fl!("inbox-open-chat")],
            Kind::Waits { chat: false } | Kind::Finished(None) => vec![fl!("inbox-open-terminal")],
            Kind::Finished(Some(steps)) => {
                steps.chips.iter().map(|chip| chip.label.clone()).collect()
            }
        }
    }

    /// The line over the choices.
    fn headline(&self) -> String {
        match &self.kind {
            Kind::Asks(request) => request.text.clone(),
            Kind::Waits { chat: true } => fl!("inbox-waits-in-chat"),
            Kind::Waits { chat: false } => fl!("inbox-waits-in-terminal"),
            Kind::Finished(_) => self.row.title.clone(),
        }
    }

    /// What it works in: its repository, else its workspace.
    fn project(&self) -> String {
        let repository = self.row.place.repository.clone();
        repository.unwrap_or_else(|| self.row.workspace.clone())
    }

    fn age(&self) -> Option<String> {
        self.row
            .since
            .map(|since| elapsed(since, SystemTime::now()))
    }

    fn status(&self) -> AgentStatus {
        self.row.state.status()
    }
}

/// `parts` that say something, as one line.
fn joined(parts: impl IntoIterator<Item = Option<String>>) -> String {
    parts
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(style) = self.style.clone() else {
            return div().into_any_element();
        };
        let theme = &style.theme;
        let body = match self.position() {
            Some(at) => self.split(&style, at, cx).into_any_element(),
            None => self.nobody(&style).into_any_element(),
        };
        // The margin holds the shadow.
        div()
            .size_full()
            .p_4()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .child(
                div()
                    .id("inbox")
                    .debug_selector(|| "inbox".into())
                    .role(Role::Dialog)
                    .aria_label(fl!("inbox-title"))
                    .size_full()
                    .overflow_hidden()
                    .rounded(px(corners::PANEL))
                    .border_1()
                    .border_color(rgb(mix(theme.background, theme.foreground, 20)))
                    .bg(rgb(theme.background))
                    .text_font(&style.ui)
                    .text_size(px(style.ui.size))
                    .text_color(rgb(theme.foreground))
                    .shadow_lg()
                    .child(body),
            )
            .into_any_element()
    }
}

impl Panel {
    fn nobody(&self, style: &Style) -> Div {
        let theme = &style.theme;
        div()
            .debug_selector(|| "inbox-empty".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(icon("icons/pass.svg", 28., theme.ink(theme.palette[2])))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("inbox-empty")),
            )
            .child(small(style).child(fl!("inbox-working", count = self.working)))
    }

    fn split(&self, style: &Style, at: usize, cx: &mut Context<Self>) -> Div {
        let theme = &style.theme;
        let waiting = self.items.iter().filter(|item| item.waiting()).count();
        let heading = |text: String| small(style).flex_none().px_2().py_1().child(text);
        let mut list = div()
            .id("inbox-list")
            .w(px(LIST_WIDTH))
            .h_full()
            .flex_none()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .bg(rgb(theme.sidebar_background()))
            // Children are clipped square, so it rounds its own corners.
            .rounded_l(px(corners::PANEL))
            .border_r_1()
            .border_color(rgb(mix(theme.background, theme.foreground, 10)));
        for (index, item) in self.items.iter().enumerate() {
            let entry = self.entry(style, index, index == at, cx);
            // With its heading in one child, the list scrolls by agent.
            list = list.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .when(index == 0 && item.waiting(), |group| {
                        group.child(heading(fl!("inbox-waiting")))
                    })
                    .when(index == waiting && !item.waiting(), |group| {
                        group
                            .when(index > 0, |group| group.pt_2())
                            .child(heading(fl!("inbox-finished")))
                    })
                    .child(entry),
            );
        }
        div()
            .size_full()
            .flex()
            .child(list)
            .child(self.detail(style, at, cx))
    }

    fn entry(
        &self,
        style: &Style,
        index: usize,
        current: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &style.theme;
        let item = &self.items[index];
        let pick = item.pick();
        let sent = answered(item, cx)
            || self
                .done
                .as_ref()
                .is_some_and(|done| done.item.pick() == pick);
        let hover = theme.active;
        div()
            .id(("inbox-entry", index))
            .debug_selector(move || format!("inbox-entry-{index}"))
            .role(Role::Button)
            .aria_label(joined([Some(item.project()), Some(item.headline())]))
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .rounded(px(corners::CONTROL))
            .cursor_pointer()
            .when(current, |row| row.bg(rgb(theme.primary_wash())))
            .when(sent, |row| row.opacity(0.45))
            .when(!current, |row| row.hover(move |row| row.bg(rgb(hover))))
            .on_click(cx.listener(move |this, _, _, cx| this.select(pick.clone(), cx)))
            .child(badge(style, item))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(item.project()))
                    .child(
                        small(style)
                            .truncate()
                            .child(joined([Some(item.row.host.clone()), item.age()])),
                    ),
            )
    }

    fn detail(&self, style: &Style, at: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &style.theme;
        let item = &self.items[at];
        let detail = match &item.kind {
            Kind::Asks(request) => request.detail.clone(),
            _ => None,
        };
        let hover = theme.active;
        let place = small(style)
            .flex()
            .items_center()
            .gap_2()
            // A long branch gives way to the rest.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .gap_1()
                    .child(div().flex_none().child(joined([
                        Some(item.row.detail.clone()),
                        Some(item.project()),
                    ])))
                    .children(
                        item.row
                            .branch
                            .clone()
                            .map(|branch| div().min_w_0().truncate().child(format!("· {branch}"))),
                    )
                    .child(div().flex_none().child(format!(
                        "· {}",
                        joined([Some(item.row.host.clone()), item.age()])
                    ))),
            )
            .child(
                div()
                    .id("inbox-open")
                    .debug_selector(|| "inbox-open".into())
                    .role(Role::Button)
                    .aria_label(fl!("inbox-open"))
                    .flex_none()
                    .p(px(4.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(move |button| button.bg(rgb(hover)))
                    .on_click(cx.listener(|this, _, window, cx| this.open(window, cx)))
                    .child(icon("icons/arrow-right.svg", 12., theme.subtext())),
            );
        div()
            .id("inbox-detail")
            .debug_selector(|| "inbox-detail".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.detail)
            .child(
                div()
                    .min_h_full()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(place)
                    .children(item.context.clone().map(|context| {
                        div()
                            .flex_none()
                            .text_color(rgb(theme.subtext()))
                            .child(context)
                    }))
                    .children(detail.map(|detail| {
                        div()
                            .debug_selector(|| "inbox-runs".into())
                            .flex_none()
                            .px_2()
                            .py(px(6.))
                            .rounded(px(corners::SMALL))
                            .bg(rgb(theme.surface))
                            .text_font(&style.mono)
                            .text_size(px(style.ui.size - 1.))
                            .child(detail)
                    }))
                    .child(div().flex_1())
                    .child(
                        div()
                            .debug_selector(|| "inbox-asks".into())
                            .flex_none()
                            .text_size(px(style.ui.size + 2.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.headline()),
                    )
                    .children(self.notice.clone().map(|notice| {
                        div()
                            .debug_selector(|| "inbox-notice".into())
                            .flex_none()
                            .text_color(rgb(theme.ink(theme.palette[3])))
                            .child(notice)
                    }))
                    .child(self.choices(style, item, cx)),
            )
    }

    /// The numbered choices. A chosen one stays marked for a moment.
    fn choices(&self, style: &Style, item: &Item, cx: &mut Context<Self>) -> Div {
        let theme = &style.theme;
        let open = self.takes_choice(Instant::now(), cx);
        let given = match &item.kind {
            Kind::Asks(request) => Outbox::given(request, cx),
            _ => None,
        };
        let held = given.as_ref().is_some_and(|given| given.held);
        let chosen = given
            .map(|given| given.index)
            .or_else(|| self.done.as_ref().map(|done| done.choice));
        let hover = theme.active;
        let rows = item
            .choices()
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let sent = chosen == Some(index);
                let border = if sent {
                    theme.primary()
                } else {
                    mix(theme.background, theme.foreground, 14)
                };
                div()
                    .id(("inbox-choice", index))
                    .debug_selector(move || format!("inbox-choice-{index}"))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_h(px(36.))
                    .px_2()
                    .py(px(4.))
                    .rounded(px(corners::CONTROL))
                    .border_1()
                    .border_color(rgb(border))
                    .bg(rgb(if sent {
                        theme.primary_wash()
                    } else {
                        theme.surface
                    }))
                    .when(!open && !sent, |row| row.opacity(0.45))
                    .when(open, |row| {
                        row.cursor_pointer().hover(move |row| row.bg(rgb(hover)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.choose(index, window, cx);
                    }))
                    .child(keycap(style, index + 1, sent))
                    // Whole: two long answers may differ only at their end.
                    .child(div().flex_1().min_w_0().child(label))
                    .when(sent && held, |row| {
                        row.child(small(style).flex_none().child(fl!("inbox-sending")))
                            .child(undo_button(style).on_click(cx.listener(
                                |this, event: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    // The second half of a double click on
                                    // the answer.
                                    if event.click_count() < 2 {
                                        this.undo(cx);
                                    }
                                },
                            )))
                    })
                    .when(sent && !held, |row| {
                        row.child(
                            div()
                                .debug_selector(|| "inbox-sent".into())
                                .flex_none()
                                .child(icon("icons/check.svg", 14., theme.primary())),
                        )
                    })
            });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(rows)
    }
}

fn undo_button(style: &Style) -> Stateful<Div> {
    let theme = &style.theme;
    let hover = theme.active;
    div()
        .id("inbox-undo")
        .debug_selector(|| "inbox-undo".into())
        .role(Role::Button)
        .aria_label(fl!("overview-answer-undo"))
        .flex_none()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .rounded(px(corners::SMALL))
        .border_1()
        .border_color(rgb(theme.primary()))
        .bg(rgb(theme.background))
        .cursor_pointer()
        .hover(move |button| button.bg(rgb(hover)))
        .child(fl!("overview-answer-undo"))
}

fn small(style: &Style) -> Div {
    div()
        .text_size(px(style.ui.size - 2.))
        .text_color(rgb(style.theme.subtext()))
}

/// The agent's mark with a dot in its state's color.
fn badge(style: &Style, item: &Item) -> Div {
    let theme = &style.theme;
    let color = style.indicators.color(item.status());
    let agent = AgentIcon::from_identity(item.row.identity.as_deref());
    div()
        .relative()
        .flex_none()
        .size(px(24.))
        .rounded(px(corners::CONTROL))
        .bg(rgb(mix(theme.background, color, 20)))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(agent.path(), 14., theme.foreground))
        .child(
            div()
                .absolute()
                .right(px(-2.))
                .bottom(px(-2.))
                .size(px(9.))
                .rounded_full()
                .border_2()
                .border_color(rgb(theme.background))
                .bg(rgb(color)),
        )
}

fn keycap(style: &Style, number: usize, chosen: bool) -> Div {
    let theme = &style.theme;
    let fill = if chosen {
        theme.primary()
    } else {
        theme.active
    };
    div()
        .flex_none()
        .size(px(22.))
        .rounded(px(corners::SMALL))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(fill))
        .text_color(rgb(if chosen {
            theme.text_on(fill)
        } else {
            theme.foreground
        }))
        .text_size(px(style.ui.size - 1.))
        .font_weight(FontWeight::SEMIBOLD)
        // Only nine have a key.
        .when(number <= 9, |cap| cap.child(number.to_string()))
}
