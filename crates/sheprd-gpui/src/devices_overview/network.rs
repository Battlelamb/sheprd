//! The Devices overview's Network & Pairing tabs: an interactive dot-grid
//! topology showing this computer, Sheprd relays, fleet links, connected hosts,
//! and paired phones, paired with grouped detail cards and quick pairing
//! actions.
// i18n: migrated

mod canvas;
mod inspector;
mod list;
pub(crate) mod model;
mod pairing;

pub(crate) use model::{
    Edge, EdgeKind, FleetRole, HostNode, LocalFleetRole, NetworkSnapshot, NodeKey, PhoneNode,
    RelayNode, RelayStanding,
};

use super::{Device, Link, Look, Route};
use crate::{
    SheprdWindow,
    browser::{Slot, TabId},
    config::{Theme, corners, mix},
    fleet::Fleet,
    i18n::fl,
    remote::Supervisor,
};
use gpui::{prelude::*, *};

/// Top-level section inside a Devices overview tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Section {
    #[default]
    Overview,
    Network,
    Pairing,
}

/// Interactive state for the Network tab inside one Devices overview page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) section: Section,
    pub(crate) selected: Option<NodeKey>,
    pub(crate) show_fleet_links: bool,
    pub(crate) show_standby_relays: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            section: Section::Overview,
            selected: None,
            show_fleet_links: true,
            show_standby_relays: true,
        }
    }
}

impl SheprdWindow {
    /// Builds the live [`NetworkSnapshot`] for the current window and search
    /// filter, reading only prepared in-memory state.
    pub(super) fn network_snapshot(
        &self,
        devices: &[Device],
        query: &str,
        cx: &App,
    ) -> NetworkSnapshot {
        let fleet = Fleet::view(cx);
        let proven_hosts = Fleet::proven_host_ids(cx);
        let health = Supervisor::health(cx);
        let remote_devices = Supervisor::devices(cx);
        let pending_joins = Fleet::joins(cx).len();
        NetworkSnapshot::build(
            devices,
            fleet,
            &proven_hosts,
            &health,
            remote_devices,
            self.config.remote.relays(),
            pending_joins,
            query,
            fl!("devices-overview-map-this"),
        )
    }

    /// The top segmented pill switcher (`Overview` | `Network` | `Pairing & Fleet`).
    pub(super) fn render_section_tabs(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        current: Section,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let online_peers = snapshot.online_peer_count();
        let pending = snapshot.pending_joins;
        let tab =
            |key: &'static str, section: Section, label: String, badge: Option<(String, bool)>| {
                let active = current == section;
                let badge_bg = if badge.as_ref().is_some_and(|(_, alert)| *alert) {
                    mix(theme.surface, theme.ink(theme.palette[3]), 20)
                } else if active {
                    mix(theme.surface, theme.primary(), 18)
                } else {
                    theme.active
                };
                let badge_fg = if badge.as_ref().is_some_and(|(_, alert)| *alert) {
                    theme.ink(theme.palette[3])
                } else if active {
                    theme.primary()
                } else {
                    theme.subtext()
                };
                div()
                    .id(SharedString::from(slot.selector(key)))
                    .debug_selector(move || slot.selector(key))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(px(corners::CONTROL))
                    .cursor_pointer()
                    .text_size(px(look.ui.size))
                    .when(active, |el| {
                        el.bg(rgb(theme.surface))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.foreground))
                            .border_1()
                            .border_color(rgb(theme.active))
                    })
                    .when(!active, |el| {
                        el.text_color(rgb(theme.subtext()))
                            .hover(|style| style.text_color(rgb(theme.foreground)))
                    })
                    .child(label)
                    .when_some(badge, |el, (text, _)| {
                        el.child(
                            div()
                                .px(px(6.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(rgb(badge_bg))
                                .text_size(px(look.ui.size - 2.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(badge_fg))
                                .child(text),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                            page.network.section = section;
                            cx.notify();
                        }
                    }))
            };

        div()
            .debug_selector(move || slot.selector("devices-section-tabs"))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(corners::PANEL))
                    .bg(rgb(mix(theme.background, theme.surface, 55)))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .child(tab(
                        "devices-section-overview",
                        Section::Overview,
                        fl!("devices-overview-tab-overview"),
                        None,
                    ))
                    .child(tab(
                        "devices-section-network",
                        Section::Network,
                        fl!("devices-overview-tab-network"),
                        Some((online_peers.to_string(), false)),
                    ))
                    .child(tab(
                        "devices-section-pairing",
                        Section::Pairing,
                        fl!("devices-overview-tab-pairing"),
                        (pending > 0).then(|| (pending.to_string(), true)),
                    )),
            )
    }

    /// Renders the Network section: dot-grid topology canvas + grouped lists.
    pub(super) fn render_network_section(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .debug_selector(move || slot.selector("devices-network"))
            .flex()
            .flex_col()
            .gap_5()
            .child(self.render_network_canvas(look, snapshot, state, slot, tab_id, cx))
            .child(self.render_network_lists(look, snapshot, state, slot, tab_id, cx))
    }

    /// Renders the Pairing & Fleet section.
    pub(super) fn render_pairing_section(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        slot: Slot,
        cx: &mut Context<Self>,
    ) -> Div {
        self.render_pairing_panel(look, snapshot, slot, cx)
    }
}

/// Accent colors used consistently across the topology canvas and detail lists.
pub(super) struct Palette {
    pub direct: u32,
    pub relay: u32,
    pub fleet: u32,
    pub online: u32,
    pub warn: u32,
    pub offline: u32,
    pub dot_grid: u32,
    pub accent_surface: u32,
    pub accent_border: u32,
    pub icon_tile: u32,
    pub relay_tile: u32,
    pub phone_tile: u32,
}

impl Palette {
    pub(super) fn of(theme: &Theme) -> Self {
        let direct = crate::menu::online(theme);
        let relay = theme.primary();
        let fleet = mix(theme.primary(), theme.foreground, 22);
        let online = crate::menu::online(theme);
        let warn = theme.ink(theme.palette[3]);
        let offline = theme.ink(theme.palette[1]);
        let dot_grid = mix(theme.surface, theme.muted, 34);
        let accent_surface = mix(theme.surface, theme.primary(), 12);
        let accent_border = mix(theme.active, theme.primary(), 55);
        let icon_tile = mix(theme.surface, theme.primary(), 16);
        let relay_tile = mix(theme.surface, theme.ink(theme.palette[5]), 16);
        let phone_tile = mix(theme.surface, online, 16);
        Self {
            direct,
            relay,
            fleet,
            online,
            warn,
            offline,
            dot_grid,
            accent_surface,
            accent_border,
            icon_tile,
            relay_tile,
            phone_tile,
        }
    }
}

pub(super) fn pill_badge(text: String, bg: u32, fg: u32, size: Pixels) -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .py(px(1.))
        .rounded_full()
        .bg(rgb(bg))
        .text_size(size)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(fg))
        .whitespace_nowrap()
        .child(text)
}

pub(super) fn status_dot(color: u32, hollow: bool) -> Div {
    let dot = div().flex_none().size(px(8.)).rounded_full();
    if hollow {
        dot.border(px(1.5)).border_color(rgb(color))
    } else {
        dot.bg(rgb(color))
    }
}

pub(super) fn relay_color(state: &RelayStanding, palette: &Palette, theme: &Theme) -> (u32, bool) {
    match state {
        RelayStanding::Listening(_) => (palette.online, false),
        RelayStanding::Connecting => (palette.warn, false),
        RelayStanding::Failed(_) => (palette.offline, false),
        RelayStanding::Standby | RelayStanding::Off => (theme.muted, true),
    }
}

pub(super) fn host_color(link: Link, palette: &Palette, theme: &Theme) -> (u32, bool) {
    match link {
        Link::Online => (palette.online, false),
        Link::Connecting => (palette.warn, false),
        Link::Offline => (palette.offline, false),
        Link::Disabled => (theme.muted, true),
    }
}
