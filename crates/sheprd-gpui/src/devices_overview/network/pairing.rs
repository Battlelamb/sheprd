//! The Pairing & Fleet tab inside the Devices overview: pending fleet join
//! requests, current fleet summary, and quick jump actions for pairing a phone,
//! managing relays, or configuring fleet membership in Settings.

use super::{LocalFleetRole, NetworkSnapshot, Palette};
use crate::{
    SheprdWindow,
    browser::Slot,
    config::corners,
    devices_overview::Look,
    fleet::Fleet,
    i18n::fl,
    settings_window::{FleetPending, open_fleet, open_remote},
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    pub(super) fn render_pairing_panel(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        slot: Slot,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let palette = Palette::of(theme);
        let joins = Fleet::joins(cx);

        let mut panel = div()
            .debug_selector(move || slot.selector("devices-pairing"))
            .flex()
            .flex_col()
            .gap_4();

        // Pending fleet join requests banner (links to Settings > Fleet where
        // admission is explicitly confirmed and signed).
        if !joins.is_empty() {
            let rows = joins.iter().enumerate().map(|(index, join)| {
                let name = crate::notifications::safe_text(&join.name, 64);
                let review_sel = slot.selector(&format!("devices-pairing-review-{index}"));
                div()
                    .when(index > 0, |row| {
                        row.border_t_1().border_color(rgb(palette.accent_border))
                    })
                    .px_4()
                    .py_3()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(fl!("devices-overview-net-join-waiting", name = name)),
                            )
                            .child(
                                div()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.subtext()))
                                    .child(fl!("devices-overview-net-join-review-hint")),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(review_sel.clone()))
                            .debug_selector(move || review_sel.clone())
                            .px_3()
                            .py(px(5.))
                            .rounded(px(corners::CONTROL))
                            .bg(rgb(theme.primary()))
                            .text_color(rgb(theme.text_on(theme.primary())))
                            .text_size(look.small())
                            .cursor_pointer()
                            .child(fl!("devices-overview-net-join-review"))
                            .on_click(cx.listener(|_, _, _, cx| {
                                let source = cx.entity().downgrade();
                                open_fleet(source, FleetPending::Nothing, cx);
                            })),
                    )
            });

            panel = panel.child(
                div()
                    .debug_selector(move || slot.selector("devices-pairing-joins"))
                    .rounded(px(corners::PANEL))
                    .border_1()
                    .border_color(rgb(palette.accent_border))
                    .bg(rgb(palette.accent_surface))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .children(rows),
            );
        }

        // Fleet summary card.
        let fleet_title = match &snapshot.this.fleet {
            LocalFleetRole::Member { fleet_short } => {
                fl!(
                    "devices-overview-net-fleet-active",
                    id = fleet_short.clone()
                )
            }
            LocalFleetRole::SharedHost { fleet_short } => {
                fl!(
                    "devices-overview-net-fleet-shared-host",
                    id = fleet_short.clone()
                )
            }
            LocalFleetRole::None => fl!("devices-overview-net-fleet-none"),
        };
        let fleet_desc = match &snapshot.this.fleet {
            LocalFleetRole::Member { .. } | LocalFleetRole::SharedHost { .. } => fl!(
                "devices-overview-net-fleet-summary",
                members = snapshot.fleet_members_total,
                online = snapshot.fleet_online_total,
                relays = snapshot.this.listening_relays
            ),
            LocalFleetRole::None => fl!("devices-overview-net-fleet-none-desc"),
        };
        let open_fleet_sel = slot.selector("devices-pairing-open-fleet");
        let fleet_card = look.panel().p_4().child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(220.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(fleet_title))
                        .child(
                            div()
                                .text_size(look.small())
                                .text_color(rgb(theme.subtext()))
                                .child(fleet_desc),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(open_fleet_sel.clone()))
                        .debug_selector(move || open_fleet_sel.clone())
                        .px_3()
                        .py(px(5.))
                        .rounded(px(corners::CONTROL))
                        .border_1()
                        .border_color(rgb(theme.active))
                        .bg(rgb(theme.background))
                        .text_size(look.small())
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme.active)))
                        .child(fl!("devices-overview-net-action-fleet-settings"))
                        .on_click(cx.listener(|_, _, _, cx| {
                            let source = cx.entity().downgrade();
                            open_fleet(source, FleetPending::Nothing, cx);
                        })),
                ),
        );

        // Quick pairing & relay actions.
        let actions_card = look
            .panel()
            .flex()
            .flex_col()
            .child(self.pairing_action_row(
                look,
                "icons/phone.svg",
                palette.phone_tile,
                palette.online,
                fl!("devices-overview-net-pair-phone-title"),
                fl!("devices-overview-net-pair-phone-desc"),
                fl!("devices-overview-net-action-pair"),
                slot.selector("devices-pairing-phone"),
                false,
                cx.listener(|this, _, _, cx| {
                    this.open_remote_pairing(cx);
                }),
            ))
            .child(self.pairing_action_row(
                look,
                "icons/globe.svg",
                palette.relay_tile,
                theme.ink(theme.palette[5]),
                fl!("devices-overview-net-configure-relays-title"),
                fl!("devices-overview-net-configure-relays-desc"),
                fl!("devices-overview-net-action-relay-settings"),
                slot.selector("devices-pairing-relays"),
                true,
                cx.listener(|_, _, _, cx| {
                    let source = cx.entity().downgrade();
                    open_remote(source, cx);
                }),
            ));

        panel.child(fleet_card).child(actions_card)
    }

    #[allow(clippy::too_many_arguments)]
    fn pairing_action_row(
        &self,
        look: &Look,
        icon: &'static str,
        tile_bg: u32,
        tile_fg: u32,
        title: String,
        description: String,
        action_label: String,
        selector: String,
        divider: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let theme = look.theme;
        div()
            .when(divider, |row| {
                row.border_t_1().border_color(rgb(theme.active))
            })
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_none()
                            .size(px(34.))
                            .rounded(px(9.))
                            .bg(rgb(tile_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(svg().path(icon).size(px(16.)).text_color(rgb(tile_fg))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .child(
                                div()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.subtext()))
                                    .child(description),
                            ),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .px_3()
                    .py(px(5.))
                    .rounded(px(corners::CONTROL))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .bg(rgb(theme.background))
                    .text_size(look.small())
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.active)))
                    .child(action_label)
                    .on_click(on_click),
            )
    }
}
