//! The agents that hold a key to the machines.

use super::{
    shell::{AppView, empty},
    theme::Palette,
    widgets::{Weight, button, icon},
};
use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use sheprd_vm_menubar::{agents, model::MenuAction};

impl AppView {
    /// The keys and how to make one, for the Agents page and the settings.
    pub(crate) fn agents_list(&self, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let events = self
            .data
            .history
            .as_ref()
            .map_or(&[][..], |history| &history.events);
        let keys = agents::keys(
            &self.data.snapshot.tokens,
            events,
            &self.clock,
            self.data.now_ms,
        );
        let none = keys.is_empty();
        div()
            .children(keys.into_iter().map(|key| {
                let (id, name) = (key.id.clone(), key.name.clone());
                let pending = self.pending(&format!("key/{id}"));
                let revoke = button(
                    SharedString::from(format!("revoke-{id}")),
                    None,
                    pending.map_or("Revoke", |pending| pending.label),
                    Weight::Danger,
                    pending.is_none(),
                    colors,
                );
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(colors.line)
                    .child(icon(key.icon, colors.sub))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(key.name),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(colors.sub)
                                    .child(key.used),
                            ),
                    )
                    .child(revoke.when(pending.is_none(), |revoke| {
                        revoke.on_click(cx.listener(move |view, _: &ClickEvent, window, cx| {
                            view.ask_revoke(id.clone(), &name, window, cx);
                        }))
                    }))
            }))
            .when(none, |list| {
                list.child(empty(
                    "No agent has a key. Connect one to let it use your machines.",
                    colors,
                ))
            })
            .child(self.connect_buttons(colors, cx))
            .child(
                div()
                    .pt(px(14.))
                    .max_w(px(560.))
                    .text_size(px(12.))
                    .text_color(colors.faint)
                    .child("Agents you run in Sheprd, and those set up for one app, need no key. They show in Overview while they use a machine."),
            )
    }

    fn connect_buttons(&self, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let connecting = self.pending("connect/").is_some();
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .pt(px(12.))
            .child(
                button(
                    "connect",
                    Some("icons/plus.svg"),
                    if connecting {
                        "Connecting…"
                    } else {
                        "Connect an agent"
                    },
                    Weight::Primary,
                    !connecting,
                    colors,
                )
                .when(!connecting, |button| {
                    button.on_click(cx.listener(|view, _: &ClickEvent, window, cx| {
                        view.ask_connect(window, cx);
                    }))
                }),
            )
            .child(
                button(
                    "copy-setup",
                    Some("icons/copy.svg"),
                    "Copy setup for one app",
                    Weight::Plain,
                    true,
                    colors,
                )
                .on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                    view.act(MenuAction::CopyStdioMcpConfig, cx);
                })),
            )
    }
}
