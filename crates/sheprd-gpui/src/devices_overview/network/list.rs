//! Grouped detail cards below the topology canvas: Fleet & connected hosts,
//! Sheprd relays, and paired phones, styled after the Moltis "Paired computers"
//! list. Clicking any row selects and highlights its path on the canvas above.

use super::{
    FleetRole, HostNode, NetworkSnapshot, NodeKey, Palette, PhoneNode, RelayNode, State,
    host_color,
    inspector::{
        direct_fleet_sync_note, host_role_badge, host_route_summary, relay_standing_short,
    },
    pill_badge, relay_color, status_dot,
};
use crate::{
    SheprdWindow,
    browser::{Slot, TabId},
    devices_overview::{Link, Look},
    i18n::fl,
    settings_window::open_remote,
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    pub(super) fn render_network_lists(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = Palette::of(look.theme);
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.hosts_list_section(look, &palette, snapshot, state, slot, tab_id, cx))
            .child(self.relays_list_section(look, &palette, snapshot, state, slot, tab_id, cx))
            .when(!snapshot.phones.is_empty(), |col| {
                col.child(
                    self.phones_list_section(look, &palette, snapshot, state, slot, tab_id, cx),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn hosts_list_section(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(look.title(
                fl!("devices-overview-net-hosts-heading"),
                snapshot.hosts.len(),
            ))
            .child(
                div()
                    .text_size(look.small())
                    .text_color(rgb(theme.muted))
                    .child(fl!("devices-overview-net-click-to-trace")),
            );

        let body = if snapshot.hosts.is_empty() {
            look.panel().p_4().child(
                div()
                    .text_size(look.small())
                    .text_color(rgb(theme.subtext()))
                    .child(fl!("devices-overview-net-no-hosts")),
            )
        } else {
            let rows = snapshot.hosts.iter().enumerate().map(|(index, host)| {
                self.network_host_row(
                    look, palette, snapshot, host, state, index, slot, tab_id, cx,
                )
            });
            look.panel()
                .debug_selector(move || slot.selector("devices-net-hosts-list"))
                .flex()
                .flex_col()
                .children(rows)
        };

        div().flex().flex_col().gap_2().child(heading).child(body)
    }

    #[allow(clippy::too_many_arguments)]
    fn network_host_row(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        host: &HostNode,
        state: &State,
        index: usize,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let key = NodeKey::Host(host.id.clone());
        let selected = state.selected.as_ref() == Some(&key);
        let (icon, tile_bg, tile_fg) = match host.fleet {
            FleetRole::Member { .. } => ("icons/computer.svg", palette.icon_tile, theme.primary()),
            FleetRole::SharedSheprd => ("icons/devices.svg", palette.icon_tile, theme.primary()),
            FleetRole::SharedAgent | FleetRole::None => {
                ("icons/terminal.svg", theme.active, theme.subtext())
            }
        };
        let badge = host_role_badge(theme, palette, &host.fleet, px(look.ui.size - 2.));
        let route_text = host_route_summary(host, snapshot);
        let status_text = match host.link {
            Link::Online => fl!("devices-overview-net-status-online"),
            Link::Connecting => fl!("devices-overview-connecting"),
            Link::Offline => fl!("devices-overview-offline"),
            Link::Disabled => fl!("devices-overview-disabled"),
        };
        let (dot_color, hollow) = host_color(host.link, palette, theme);
        let description = host_row_description(host, snapshot);
        let sel = slot.selector(&format!("devices-net-row-host-{}", host.id));

        div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .when(index > 0, |row| {
                row.border_t_1().border_color(rgb(theme.active))
            })
            .when(selected, |row| row.bg(rgb(palette.accent_surface)))
            .px_4()
            .py(px(11.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_tile(icon, tile_bg, tile_fg))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(host.label.clone()),
                                    )
                                    .children(badge),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.subtext()))
                                    .child(description),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(route_pill(theme, route_text, look.small()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(look.small())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(dot_color))
                            .child(status_dot(dot_color, hollow))
                            .child(status_text),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(px(12.))
                            .text_color(rgb(theme.muted)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    if page.network.selected.as_ref() == Some(&key) {
                        page.network.selected = None;
                    } else {
                        page.network.selected = Some(key.clone());
                    }
                    cx.notify();
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn relays_list_section(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let manage_sel = slot.selector("devices-net-manage-relays");
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(look.title(
                fl!("devices-overview-net-relays-heading"),
                snapshot.relays.len(),
            ))
            .child(
                div()
                    .id(SharedString::from(manage_sel.clone()))
                    .debug_selector(move || manage_sel.clone())
                    .cursor_pointer()
                    .text_size(look.small())
                    .text_color(rgb(theme.primary()))
                    .hover(|s| s.underline())
                    .child(fl!("devices-overview-net-action-relay-settings"))
                    .on_click(cx.listener(|_, _, _, cx| {
                        let source = cx.entity().downgrade();
                        open_remote(source, cx);
                    })),
            );

        let body = if snapshot.relays.is_empty() {
            look.panel().p_4().child(
                div()
                    .text_size(look.small())
                    .text_color(rgb(theme.subtext()))
                    .child(fl!("devices-overview-net-no-relays")),
            )
        } else {
            let rows = snapshot.relays.iter().enumerate().map(|(index, relay)| {
                self.relay_row(look, palette, relay, state, index, slot, tab_id, cx)
            });
            look.panel()
                .debug_selector(move || slot.selector("devices-net-relays-list"))
                .flex()
                .flex_col()
                .children(rows)
        };

        div().flex().flex_col().gap_2().child(heading).child(body)
    }

    #[allow(clippy::too_many_arguments)]
    fn relay_row(
        &self,
        look: &Look,
        palette: &Palette,
        relay: &RelayNode,
        state: &State,
        index: usize,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let key = NodeKey::Relay(relay.id.clone());
        let selected = state.selected.as_ref() == Some(&key);
        let icon = if relay.private {
            "icons/shield.svg"
        } else {
            "icons/globe.svg"
        };
        let badge = if relay.private {
            pill_badge(
                fl!("devices-overview-net-badge-private"),
                palette.relay_tile,
                theme.ink(theme.palette[5]),
                px(look.ui.size - 2.),
            )
        } else {
            pill_badge(
                fl!("devices-overview-net-badge-public"),
                theme.active,
                theme.subtext(),
                px(look.ui.size - 2.),
            )
        };
        let (dot_color, hollow) = relay_color(&relay.state, palette, theme);
        let status_label = relay_standing_short(&relay.state);
        let rtt = relay
            .state
            .rtt_ms()
            .map(|ms| fl!("devices-overview-net-ms", ms = ms));
        let detail = if relay.host_ids.is_empty() {
            relay.endpoint.clone()
        } else {
            fl!(
                "devices-overview-net-relay-detail",
                endpoint = relay.endpoint.clone(),
                count = relay.host_ids.len()
            )
        };
        let sel = slot.selector(&format!("devices-net-row-relay-{index}"));

        div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .when(index > 0, |row| {
                row.border_t_1().border_color(rgb(theme.active))
            })
            .when(selected, |row| row.bg(rgb(palette.accent_surface)))
            .px_4()
            .py(px(11.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_tile(
                        icon,
                        palette.relay_tile,
                        theme.ink(theme.palette[5]),
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(relay.label.clone()),
                                    )
                                    .child(badge),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.subtext()))
                                    .child(detail),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(look.small())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(dot_color))
                            .child(status_dot(dot_color, hollow))
                            .child(status_label),
                    )
                    .when_some(rtt, |row, ms| row.child(look.mono(ms)))
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(px(12.))
                            .text_color(rgb(theme.muted)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    if page.network.selected.as_ref() == Some(&key) {
                        page.network.selected = None;
                    } else {
                        page.network.selected = Some(key.clone());
                    }
                    cx.notify();
                }
            }))
    }

    #[allow(clippy::too_many_arguments)]
    fn phones_list_section(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let heading = look.title(
            fl!("devices-overview-net-phones-heading"),
            snapshot.phones.len(),
        );
        let rows = snapshot.phones.iter().enumerate().map(|(index, phone)| {
            self.phone_row(look, palette, phone, state, index, slot, tab_id, cx)
        });
        div().flex().flex_col().gap_2().child(heading).child(
            look.panel()
                .debug_selector(move || slot.selector("devices-net-phones-list"))
                .flex()
                .flex_col()
                .children(rows),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn phone_row(
        &self,
        look: &Look,
        palette: &Palette,
        phone: &PhoneNode,
        state: &State,
        index: usize,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let key = NodeKey::Phone(phone.id.clone());
        let selected = state.selected.as_ref() == Some(&key);
        let (dot_color, hollow) = if phone.connected {
            (palette.online, false)
        } else {
            (theme.muted, true)
        };
        let status_text = if phone.connected {
            fl!("devices-overview-net-status-online")
        } else {
            fl!("devices-overview-net-phone-paired")
        };
        let desc = match &phone.via {
            Some(via) => fl!("devices-overview-net-phone-via", computer = via.clone()),
            None => fl!("devices-overview-net-phone-direct"),
        };
        let sel = slot.selector(&format!("devices-net-row-phone-{}", phone.id));

        div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .when(index > 0, |row| {
                row.border_t_1().border_color(rgb(theme.active))
            })
            .when(selected, |row| row.bg(rgb(palette.accent_surface)))
            .px_4()
            .py(px(11.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_tile(
                        "icons/phone.svg",
                        palette.phone_tile,
                        palette.online,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(phone.name.clone()),
                                    )
                                    .when(phone.in_fleet, |row| {
                                        row.child(pill_badge(
                                            fl!("devices-overview-net-badge-fleet"),
                                            palette.icon_tile,
                                            theme.primary(),
                                            px(look.ui.size - 2.),
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(look.small())
                                    .text_color(rgb(theme.subtext()))
                                    .child(desc),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(look.small())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(dot_color))
                            .child(status_dot(dot_color, hollow))
                            .child(status_text),
                    )
                    .child(
                        svg()
                            .path("icons/chevron-right.svg")
                            .size(px(12.))
                            .text_color(rgb(theme.muted)),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    if page.network.selected.as_ref() == Some(&key) {
                        page.network.selected = None;
                    } else {
                        page.network.selected = Some(key.clone());
                    }
                    cx.notify();
                }
            }))
    }
}

fn icon_tile(path: &'static str, bg: u32, fg: u32) -> Div {
    div()
        .flex_none()
        .size(px(34.))
        .rounded(px(9.))
        .bg(rgb(bg))
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(path).size(px(16.)).text_color(rgb(fg)))
}

fn route_pill(theme: &crate::config::Theme, text: String, size: Pixels) -> Div {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .border_1()
        .border_color(rgb(theme.active))
        .bg(rgb(theme.background))
        .text_size(size)
        .text_color(rgb(theme.subtext()))
        .whitespace_nowrap()
        .child(text)
}

fn host_row_description(host: &HostNode, snapshot: &NetworkSnapshot) -> String {
    let mut parts = Vec::new();
    if !host.address.is_empty() {
        parts.push(host.address.clone());
    }
    if let Some(sync_note) = direct_fleet_sync_note(host, snapshot) {
        parts.push(sync_note);
    } else {
        match host.fleet {
            FleetRole::Member {
                follow_parent: true,
                ..
            } => {
                parts.push(fl!("devices-overview-net-fleet-following"));
            }
            FleetRole::Member {
                follows_me: true, ..
            } => {
                parts.push(fl!("devices-overview-net-fleet-follower"));
            }
            FleetRole::Member { tunneled: true, .. } => {
                parts.push(fl!("devices-overview-net-fleet-tunneled"));
            }
            FleetRole::Member { .. } => {
                parts.push(fl!("devices-overview-net-fleet-member"));
            }
            FleetRole::SharedSheprd | FleetRole::SharedAgent => {
                parts.push(fl!("devices-overview-net-grants", count = host.grants));
            }
            FleetRole::None => {}
        }
    }
    if host.link == Link::Online && host.agents_total > 0 {
        parts.push(fl!(
            "devices-overview-agents-working",
            working = host.agents_working,
            total = host.agents_total
        ));
    }
    parts
        .into_iter()
        .reduce(|first, second| fl!("devices-overview-net-join", first = first, second = second))
        .unwrap_or_default()
}
