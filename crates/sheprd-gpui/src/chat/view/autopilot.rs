//! Auto's band over the composer: what it does now, with Turn off, and
//! Resume once it stopped on its own. The switch that turns it on leads
//! the Next row (`super::next_steps`).

use crate::chat::chats::ChatPane;
use crate::i18n::fl;
use crate::{
    SheprdWindow,
    config::{corners, mix},
};
use gpui::{prelude::*, *};
use sheprd_remote_control::control::autopilot::{MAX_STEPS, Phase, Stop};

/// What the band says in `phase`, after `steps` prompts.
pub(crate) fn status(phase: &Phase, steps: u8) -> Option<String> {
    Some(match phase {
        Phase::Off => return None,
        Phase::Watching => fl!("chat-auto-watching"),
        Phase::Working { label } => fl!(
            "chat-auto-working",
            step = label.clone(),
            count = steps.max(1),
            limit = MAX_STEPS
        ),
        Phase::WaitingForChecks => fl!("chat-auto-checks"),
        Phase::Settling => fl!("chat-auto-settling"),
        Phase::Ready {
            pull_request: Some(number),
        } => fl!("chat-auto-ready", number = *number),
        Phase::Ready { pull_request: None } => fl!("chat-auto-ready-plain"),
        Phase::Idle => fl!("chat-auto-idle"),
        Phase::Stopped(Stop::Limit) => fl!("chat-auto-stopped-limit", limit = MAX_STEPS),
        Phase::Stopped(Stop::NoProgress) => fl!("chat-auto-stopped-stuck"),
        Phase::Stopped(Stop::Cancelled) => fl!("chat-auto-stopped-cancelled"),
    })
}

/// Auto is busy on the person's behalf: the Next chips give way to the band.
pub(crate) fn hides_chips(phase: &Phase) -> bool {
    matches!(
        phase,
        Phase::Working { .. } | Phase::WaitingForChecks | Phase::Settling
    )
}

impl SheprdWindow {
    /// The band, while Auto is on in `chat`.
    pub(super) fn render_chat_autopilot(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let phase = chat.autopilot.phase();
        let text = status(&phase, chat.autopilot.steps())?;
        let theme = &self.theme;
        let small = self.chat_small_text();
        let accent = theme.primary();
        let stopped = matches!(phase, Phase::Stopped(_));
        let ready = matches!(phase, Phase::Ready { .. });
        let dot = if stopped { theme.subtext() } else { accent };
        let button = |id: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(corners::CONTROL))
                .text_size(small)
                .text_color(rgb(theme.foreground))
                .cursor_pointer()
                .hover(|button| button.bg(rgb(theme.active)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        let resume_in = chat.target.pane_id.clone();
        let off_in = chat.target.pane_id.clone();
        Some(
            div()
                .id("chat-auto-band")
                .debug_selector(|| "chat-auto-band".into())
                .flex()
                .items_center()
                .gap(px(8.))
                .mx(px(4.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(corners::CONTROL))
                .border_1()
                .border_color(rgb(mix(theme.surface, accent, 30)))
                .bg(rgb(mix(theme.surface, accent, if ready { 16 } else { 8 })))
                .text_size(small)
                .child(div().flex_none().size(px(7.)).rounded_full().bg(rgb(dot)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(theme.foreground))
                        .child(text),
                )
                .when(stopped, |band| {
                    band.child(
                        button("chat-auto-resume", fl!("chat-auto-resume")).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.set_chat_autopilot(&resume_in, true, cx);
                            },
                        )),
                    )
                })
                .child(
                    button("chat-auto-off", fl!("chat-auto-off")).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.set_chat_autopilot(&off_in, false, cx);
                        },
                    )),
                ),
        )
    }

    /// The switch leading the Next row while Auto is off.
    pub(super) fn render_chat_autopilot_switch(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let pane_id = chat.target.pane_id.clone();
        div()
            .id("chat-auto-switch")
            .debug_selector(|| "chat-auto-switch".into())
            .role(Role::Switch)
            .aria_label(fl!("chat-auto-switch"))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_size(small)
            .text_color(rgb(theme.subtext()))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.set_chat_autopilot(&pane_id, true, cx);
            }))
            .child(
                div()
                    .w(px(26.))
                    .h(px(15.))
                    .p(px(2.))
                    .rounded_full()
                    .bg(rgb(theme.active))
                    .child(div().size(px(11.)).rounded_full().bg(rgb(theme.surface))),
            )
            .child(fl!("chat-auto-switch"))
    }
}

#[cfg(test)]
mod tests;
