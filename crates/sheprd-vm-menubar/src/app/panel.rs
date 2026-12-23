//! The panel under the menu bar item: what runs, who needs the person, and
//! the way into the app.

use super::{
    shell::{AppView, Page},
    theme::Palette,
    widgets::{Weight, button, icon_button, machine_chip, place_line},
    windows::{self, PANEL_EDGE, PANEL_WIDTH},
};
use gpui::{AnyElement, ClickEvent, Context, Div, FontWeight, MouseButton, div, prelude::*, px};
use sheprd_vm_menubar::{
    model::MenuAction,
    overview::{self, MachineView, Slot},
};

impl AppView {
    pub(crate) fn panel(&self, colors: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let live: Vec<MachineView> = overview::slots(&self.data.snapshot)
            .into_iter()
            .filter_map(|slot| match slot {
                Slot::Machine(machine) => Some(*machine),
                Slot::Elsewhere | Slot::Free => None,
            })
            .collect();
        let line = || div().flex_none().h(px(1.)).bg(colors.line);
        let nothing = if self.data.snapshot.connected {
            "No machine is running.".to_owned()
        } else {
            let error = self.data.snapshot.last_error.clone();
            error.unwrap_or_else(|| "Connecting to your machines…".to_owned())
        };
        let card = div()
            .id("panel")
            .occlude()
            .flex()
            .flex_col()
            .w(PANEL_WIDTH)
            .max_h_full()
            .rounded(px(12.))
            .border_1()
            .border_color(colors.line)
            .bg(colors.window)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("panel-machines")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(12.))
                    .p(px(14.))
                    .children(self.install_notice(colors, cx).map(|notice| notice.mb_0()))
                    .when(live.is_empty(), |list| {
                        list.child(div().text_color(colors.sub).child(nothing))
                    })
                    .children(live.iter().enumerate().map(|(index, machine)| {
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap(px(12.))
                            .when(index > 0, |row| row.child(line()))
                            .child(self.panel_machine(machine, colors, cx))
                    })),
            )
            .child(line())
            .child(self.panel_footer(colors, cx));
        div()
            .id("panel-veil")
            .key_context("Panel")
            .size_full()
            .p(PANEL_EDGE)
            // Beside the card is another app, as far as the person sees.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.remove_window())
            .child(card)
            .into_any_element()
    }

    fn panel_machine(
        &self,
        machine: &MachineView,
        colors: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let status = machine
            .detail()
            .unwrap_or_else(|| machine.state_label().to_owned());
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(machine.name.clone()),
                    )
                    .child(div().flex_none().child(machine_chip(machine, colors))),
            )
            .children(machine.who.as_ref().and_then(|who| place_line(who, colors)))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div().flex_none().w(px(140.)).child(
                            self.open_machine(
                                format!("panel-screen-{}", machine.name).into(),
                                &machine.name,
                                cx,
                            )
                            .child(self.picture(machine, colors)),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w_full()
                                    .line_clamp(3)
                                    .text_size(px(12.))
                                    .text_color(colors.sub)
                                    .child(status),
                            )
                            .children(self.primary_button(machine, colors, cx)),
                    ),
            )
    }

    fn panel_footer(&self, colors: &Palette, cx: &mut Context<Self>) -> Div {
        let disconnecting = self.pending("").map(|pending| pending.label);
        let row = || div().flex().items_center().justify_between().gap(px(8.));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .p(px(12.))
            .child(
                row()
                    .child(
                        button(
                            "panel-open",
                            None,
                            "Open Sheprd VM",
                            Weight::Plain,
                            true,
                            colors,
                        )
                        .on_click(cx.listener(
                            |_, _: &ClickEvent, _, cx| {
                                cx.defer(|cx| windows::open_main(None, cx));
                            },
                        )),
                    )
                    .child(
                        icon_button(
                            "panel-settings",
                            "icons/settings.svg",
                            "Settings",
                            Weight::Plain,
                            colors,
                        )
                        .on_click(cx.listener(
                            |_, _: &ClickEvent, _, cx| {
                                cx.defer(windows::open_settings);
                            },
                        )),
                    ),
            )
            .child(
                row()
                    // One press: whoever reaches for it here is in a hurry.
                    .child(
                        button(
                            "panel-disconnect",
                            Some("icons/plug.svg"),
                            disconnecting.unwrap_or("Disconnect all agents"),
                            Weight::Danger,
                            disconnecting.is_none(),
                            colors,
                        )
                        .when(disconnecting.is_none(), |button| {
                            button.on_click(cx.listener(|view, _: &ClickEvent, _, cx| {
                                view.act(MenuAction::EmergencyDisconnect, cx);
                            }))
                        }),
                    )
                    .child(
                        button("panel-quit", None, "Quit", Weight::Plain, true, colors).on_click(
                            cx.listener(|_, _: &ClickEvent, _, cx| cx.defer(windows::quit)),
                        ),
                    ),
            )
    }

    /// Whether this is the panel, whose pages open in the main window.
    pub(crate) fn is_panel(&self) -> bool {
        self.page == Page::Panel
    }
}
