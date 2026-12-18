//! Inline node inspector bar and shared badge/label helpers for the Network
//! topology canvas and grouped detail lists.

use super::{FleetRole, HostNode, NetworkSnapshot, NodeKey, Palette, RelayStanding, pill_badge};
use crate::{
    SheprdWindow,
    browser::{Slot, TabId},
    config::corners,
    devices_overview::{Link, Look},
    i18n::fl,
    settings_window::{FleetPending, open_fleet, open_remote},
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_network_inspector(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        key: &NodeKey,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let theme = look.theme;
        let (title, detail, actions) = match key {
            NodeKey::This => {
                let detail = fl!(
                    "devices-overview-net-insp-this",
                    relays = snapshot.this.listening_relays,
                    working = snapshot.this.agents_working,
                    total = snapshot.this.agents_total
                );
                let pair = self.network_insp_button(
                    look,
                    slot.selector("devices-net-insp-pair"),
                    fl!("devices-overview-net-action-pair"),
                    true,
                    cx.listener(|this, _, _, cx| {
                        this.open_remote_pairing(cx);
                    }),
                );
                let fleet = self.network_insp_button(
                    look,
                    slot.selector("devices-net-insp-fleet"),
                    fl!("devices-overview-net-action-fleet-settings"),
                    false,
                    cx.listener(|_, _, _, cx| {
                        let source = cx.entity().downgrade();
                        open_fleet(source, FleetPending::Nothing, cx);
                    }),
                );
                (snapshot.this.label.clone(), detail, vec![pair, fleet])
            }
            NodeKey::Relay(id) => {
                let relay = snapshot.relays.iter().find(|r| r.id == *id)?;
                let detail = fl!(
                    "devices-overview-net-insp-relay",
                    endpoint = relay.endpoint.clone(),
                    status = relay_standing_short(&relay.state),
                    count = relay.host_ids.len()
                );
                let manage = self.network_insp_button(
                    look,
                    slot.selector("devices-net-insp-relays"),
                    fl!("devices-overview-net-action-relay-settings"),
                    true,
                    cx.listener(|_, _, _, cx| {
                        let source = cx.entity().downgrade();
                        open_remote(source, cx);
                    }),
                );
                (relay.label.clone(), detail, vec![manage])
            }
            NodeKey::Host(id) => {
                let host = snapshot.hosts.iter().find(|h| h.id == *id)?;
                let via = host_route_summary(host, snapshot);
                let sync_note = direct_fleet_sync_note(host, snapshot);
                let mut detail = if host.address.is_empty() {
                    via
                } else {
                    fl!(
                        "devices-overview-net-join",
                        first = via,
                        second = host.address.clone()
                    )
                };
                if let Some(note) = sync_note {
                    detail = fl!("devices-overview-net-join", first = detail, second = note);
                }
                let mut btns = Vec::new();
                if let Some(endpoint_id) = host.endpoint_id.clone() {
                    btns.push(self.network_insp_button(
                        look,
                        slot.selector("devices-net-insp-open-host"),
                        fl!("devices-overview-net-action-open-host"),
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.select_endpoint(&endpoint_id, cx);
                        }),
                    ));
                }
                if host.fleet.in_fleet() {
                    btns.push(self.network_insp_button(
                        look,
                        slot.selector("devices-net-insp-host-fleet"),
                        fl!("devices-overview-net-action-fleet-settings"),
                        false,
                        cx.listener(|_, _, _, cx| {
                            let source = cx.entity().downgrade();
                            open_fleet(source, FleetPending::Nothing, cx);
                        }),
                    ));
                }
                (host.label.clone(), detail, btns)
            }
            NodeKey::Phone(id) => {
                let phone = snapshot.phones.iter().find(|p| p.id == *id)?;
                let detail = if phone.connected {
                    fl!("devices-overview-net-phone-connected")
                } else {
                    fl!("devices-overview-net-phone-paired")
                };
                let manage = self.network_insp_button(
                    look,
                    slot.selector("devices-net-insp-remote"),
                    fl!("devices-overview-net-action-remote-settings"),
                    true,
                    cx.listener(|_, _, _, cx| {
                        let source = cx.entity().downgrade();
                        open_remote(source, cx);
                    }),
                );
                (phone.name.clone(), detail, vec![manage])
            }
        };

        let close_sel = slot.selector("devices-net-insp-close");
        let close = div()
            .id(SharedString::from(close_sel.clone()))
            .debug_selector(move || close_sel.clone())
            .size(px(24.))
            .rounded(px(corners::CONTROL))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .child(
                svg()
                    .path("icons/close.svg")
                    .size(px(12.))
                    .text_color(rgb(theme.subtext())),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    page.network.selected = None;
                    cx.notify();
                }
            }));

        Some(
            div()
                .debug_selector(move || slot.selector("devices-net-inspector"))
                .px_3()
                .py(px(10.))
                .rounded(px(corners::CONTROL + 2.))
                .border_1()
                .border_color(rgb(palette.accent_border))
                .bg(rgb(palette.accent_surface))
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
                                .text_color(rgb(theme.foreground))
                                .child(title),
                        )
                        .child(look.mono(detail)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(actions)
                        .child(close),
                ),
        )
    }

    fn network_insp_button(
        &self,
        look: &Look,
        selector: String,
        label: String,
        primary: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let theme = look.theme;
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .px(px(10.))
            .py(px(4.))
            .rounded(px(corners::CONTROL))
            .cursor_pointer()
            .text_size(look.small())
            .when(primary, |el| {
                el.bg(rgb(theme.primary()))
                    .text_color(rgb(theme.text_on(theme.primary())))
            })
            .when(!primary, |el| {
                el.bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .text_color(rgb(theme.foreground))
                    .hover(|style| style.bg(rgb(theme.active)))
            })
            .child(label)
            .on_click(on_click)
    }
}

pub(super) fn relay_standing_short(state: &RelayStanding) -> String {
    match state {
        RelayStanding::Listening(Some(ms)) => {
            fl!("devices-overview-net-relay-listening-ms", ms = ms)
        }
        RelayStanding::Listening(None) => fl!("devices-overview-net-relay-listening"),
        RelayStanding::Standby => fl!("devices-overview-net-relay-standby"),
        RelayStanding::Connecting => fl!("devices-overview-connecting"),
        RelayStanding::Failed(_) => fl!("devices-overview-net-relay-failed"),
        RelayStanding::Off => fl!("devices-overview-net-relay-off"),
    }
}

pub(super) fn host_role_badge(
    theme: &crate::config::Theme,
    palette: &Palette,
    role: &FleetRole,
    size: Pixels,
) -> Option<Div> {
    match role {
        FleetRole::Member { anchor: true, .. } => Some(pill_badge(
            fl!("devices-overview-net-badge-anchor"),
            palette.icon_tile,
            theme.primary(),
            size,
        )),
        FleetRole::Member { .. } => Some(pill_badge(
            fl!("devices-overview-net-badge-fleet"),
            palette.icon_tile,
            theme.primary(),
            size,
        )),
        FleetRole::SharedSheprd => Some(pill_badge(
            fl!("devices-overview-net-badge-shared"),
            theme.active,
            theme.subtext(),
            size,
        )),
        FleetRole::SharedAgent => Some(pill_badge(
            fl!("devices-overview-net-badge-agent"),
            theme.active,
            theme.subtext(),
            size,
        )),
        FleetRole::None => None,
    }
}

pub(super) fn host_node_subtitle(host: &HostNode) -> String {
    match host.link {
        Link::Online if host.agents_total > 0 => fl!(
            "devices-overview-agents-working",
            working = host.agents_working,
            total = host.agents_total
        ),
        Link::Online => match host.fleet {
            FleetRole::Member {
                follow_parent: true,
                ..
            } => fl!("devices-overview-net-fleet-following"),
            FleetRole::Member {
                follows_me: true, ..
            } => fl!("devices-overview-net-fleet-follower"),
            FleetRole::Member { tunneled: true, .. } => fl!("devices-overview-net-fleet-tunneled"),
            FleetRole::Member { .. } => fl!("devices-overview-net-fleet-member"),
            FleetRole::SharedAgent => fl!("devices-overview-net-relay-agent"),
            _ => fl!("devices-overview-no-agents"),
        },
        Link::Connecting => fl!("devices-overview-connecting"),
        Link::Offline => fl!("devices-overview-offline"),
        Link::Disabled => fl!("devices-overview-disabled"),
    }
}

/// Optional label describing a direct host's separate fleet-log sync relay, so
/// the direct SSH route stays distinct from its background fleet sync tunnel.
pub(super) fn direct_fleet_sync_note(
    host: &HostNode,
    snapshot: &NetworkSnapshot,
) -> Option<String> {
    if !host.direct {
        return None;
    }
    let active_id = host.active_relay.as_deref()?;
    let relay = snapshot.relays.iter().find(|r| r.id == active_id)?;
    Some(fl!(
        "devices-overview-net-fleet-synced-via",
        relay = relay.label.clone()
    ))
}

pub(super) fn host_route_summary(host: &HostNode, snapshot: &NetworkSnapshot) -> String {
    if host.direct {
        return match host.route {
            crate::devices_overview::Route::Local | crate::devices_overview::Route::This => {
                fl!("devices-overview-net-route-local")
            }
            crate::devices_overview::Route::Wsl => fl!("devices-overview-net-route-wsl"),
            #[cfg(feature = "cloud")]
            crate::devices_overview::Route::Cloud => fl!("devices-overview-net-route-cloud"),
            crate::devices_overview::Route::Ssh | crate::devices_overview::Route::Relay => {
                fl!("devices-overview-net-route-direct")
            }
        };
    }
    if let Some(active_id) = &host.active_relay
        && let Some(relay) = snapshot.relays.iter().find(|r| r.id == *active_id)
    {
        return fl!(
            "devices-overview-net-route-via",
            relay = relay.label.clone()
        );
    }
    if let Some(relay) = host
        .relays
        .iter()
        .find_map(|id| {
            snapshot
                .relays
                .iter()
                .find(|r| r.id == *id && r.state.is_listening())
        })
        .or_else(|| {
            host.relays
                .iter()
                .find_map(|id| snapshot.relays.iter().find(|r| r.id == *id))
        })
    {
        return fl!(
            "devices-overview-net-route-via",
            relay = relay.label.clone()
        );
    }
    fl!("devices-overview-net-route-relay")
}
