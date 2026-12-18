//! Interactive dot-grid topology canvas: three horizontal tiers (Local +
//! Paired Phones, Sheprd Relays, Connected & Fleet Hosts) over a custom GPUI
//! vector layer that paints the dot grid and typed connection edges using the
//! exact laid-out bounds of every node on the same frame.

use super::{
    Edge, EdgeKind, FleetRole, HostNode, LocalFleetRole, NetworkSnapshot, NodeKey, Palette,
    RelayNode, State, host_color,
    inspector::{host_node_subtitle, host_role_badge, relay_standing_short},
    pill_badge, relay_color, status_dot,
};
use crate::{
    SheprdWindow,
    browser::{Slot, TabId},
    config::corners,
    devices_overview::Look,
    i18n::fl,
};
use gpui::{prelude::*, *};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};

const DOT_SPACING: f32 = 16.;
const DOT_RADIUS: f32 = 0.85;

type NodeBounds = Rc<RefCell<HashMap<NodeKey, Bounds<Pixels>>>>;

impl SheprdWindow {
    pub(super) fn render_network_canvas(
        &self,
        look: &Look,
        snapshot: &NetworkSnapshot,
        state: &State,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let palette = Palette::of(theme);
        let bounds_map: NodeBounds = Rc::new(RefCell::new(HashMap::new()));
        let edges = snapshot.edges(state.show_fleet_links, state.show_standby_relays);
        let related = state
            .selected
            .as_ref()
            .map(|key| snapshot.related(key, state.show_fleet_links, state.show_standby_relays));
        let visible_relays = snapshot.visible_relays(state.show_standby_relays);

        let stage = div()
            .relative()
            .w_full()
            .min_h(px(230.))
            .py_3()
            .px_2()
            .child(paint_stage_backdrop(
                bounds_map.clone(),
                edges,
                related.clone(),
                state.selected.is_some(),
                palette.dot_grid,
                palette.direct,
                palette.relay,
                palette.fleet,
                palette.offline,
                theme.muted,
            ))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(px(30.))
                    .child(self.tier_local(
                        look,
                        &palette,
                        snapshot,
                        state,
                        related.as_ref(),
                        &bounds_map,
                        slot,
                        tab_id,
                        cx,
                    ))
                    .when(!visible_relays.is_empty(), |col| {
                        col.child(self.tier_relays(
                            look,
                            &palette,
                            &visible_relays,
                            state,
                            related.as_ref(),
                            &bounds_map,
                            slot,
                            tab_id,
                            cx,
                        ))
                    })
                    .child(self.tier_hosts(
                        look,
                        &palette,
                        &snapshot.hosts,
                        state,
                        related.as_ref(),
                        &bounds_map,
                        slot,
                        tab_id,
                        cx,
                    )),
            );

        let inspector = state.selected.as_ref().and_then(|key| {
            self.render_network_inspector(look, &palette, snapshot, key, slot, tab_id, cx)
        });

        look.panel()
            .debug_selector(move || slot.selector("devices-network-canvas"))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(canvas_toolbar(
                look, &palette, state, snapshot, slot, tab_id, cx,
            ))
            .child(stage)
            .children(inspector)
    }

    #[allow(clippy::too_many_arguments)]
    fn tier_local(
        &self,
        look: &Look,
        palette: &Palette,
        snapshot: &NetworkSnapshot,
        state: &State,
        related: Option<&HashSet<NodeKey>>,
        bounds_map: &NodeBounds,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let this_key = NodeKey::This;
        let selected = state.selected.as_ref() == Some(&this_key);
        let dimmed = related.is_some_and(|set| !set.contains(&this_key));
        let subtitle = match &snapshot.this.fleet {
            LocalFleetRole::Member { fleet_short } => {
                fl!("devices-overview-net-local-fleet", id = fleet_short.clone())
            }
            LocalFleetRole::SharedHost { fleet_short } => {
                fl!(
                    "devices-overview-net-local-shared",
                    id = fleet_short.clone()
                )
            }
            LocalFleetRole::None => fl!("devices-overview-net-local-gateway"),
        };
        let badge = match &snapshot.this.fleet {
            LocalFleetRole::Member { .. } if snapshot.this.is_anchor => Some(pill_badge(
                fl!("devices-overview-net-badge-anchor"),
                palette.icon_tile,
                theme.primary(),
                px(look.ui.size - 3.),
            )),
            LocalFleetRole::Member { .. } => Some(pill_badge(
                fl!("devices-overview-net-badge-fleet"),
                palette.icon_tile,
                theme.primary(),
                px(look.ui.size - 3.),
            )),
            LocalFleetRole::SharedHost { .. } => Some(pill_badge(
                fl!("devices-overview-net-badge-shared"),
                theme.active,
                theme.subtext(),
                px(look.ui.size - 3.),
            )),
            LocalFleetRole::None => None,
        };

        let this_card = self.node_card(
            look,
            "devices-net-node-this".into(),
            this_key,
            "icons/computer.svg",
            palette.icon_tile,
            theme.primary(),
            snapshot.this.label.clone(),
            subtitle,
            badge,
            (palette.online, false),
            true,
            false,
            selected,
            dimmed,
            bounds_map,
            slot,
            tab_id,
            cx,
        );

        let phones = snapshot.phones.iter().map(|phone| {
            let key = NodeKey::Phone(phone.id.clone());
            let selected = state.selected.as_ref() == Some(&key);
            let dimmed = related.is_some_and(|set| !set.contains(&key));
            let sub = if phone.connected {
                fl!("devices-overview-net-phone-connected")
            } else {
                fl!("devices-overview-net-phone-paired")
            };
            let badge = phone.in_fleet.then(|| {
                pill_badge(
                    fl!("devices-overview-net-badge-fleet"),
                    palette.icon_tile,
                    theme.primary(),
                    px(look.ui.size - 3.),
                )
            });
            let dot = if phone.connected {
                (palette.online, false)
            } else {
                (theme.muted, true)
            };
            self.node_card(
                look,
                format!("devices-net-node-phone-{}", phone.id),
                key,
                "icons/phone.svg",
                palette.phone_tile,
                palette.online,
                phone.name.clone(),
                sub,
                badge,
                dot,
                false,
                false,
                selected,
                dimmed,
                bounds_map,
                slot,
                tab_id,
                cx,
            )
        });

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_4()
            .child(this_card)
            .children(phones)
    }

    #[allow(clippy::too_many_arguments)]
    fn tier_relays(
        &self,
        look: &Look,
        palette: &Palette,
        relays: &[&RelayNode],
        state: &State,
        related: Option<&HashSet<NodeKey>>,
        bounds_map: &NodeBounds,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let nodes = relays.iter().enumerate().map(|(index, relay)| {
            let key = NodeKey::Relay(relay.id.clone());
            let selected = state.selected.as_ref() == Some(&key);
            let dimmed = related.is_some_and(|set| !set.contains(&key));
            let icon = if relay.private {
                "icons/shield.svg"
            } else {
                "icons/globe.svg"
            };
            let sub = relay_standing_short(&relay.state);
            let badge = relay.private.then(|| {
                pill_badge(
                    fl!("devices-overview-net-badge-private"),
                    palette.relay_tile,
                    theme.ink(theme.palette[5]),
                    px(look.ui.size - 3.),
                )
            });
            let dot = relay_color(&relay.state, palette, theme);
            self.node_card(
                look,
                format!("devices-net-node-relay-{index}"),
                key,
                icon,
                palette.relay_tile,
                theme.ink(theme.palette[5]),
                relay.label.clone(),
                sub,
                badge,
                dot,
                false,
                true,
                selected,
                dimmed,
                bounds_map,
                slot,
                tab_id,
                cx,
            )
        });

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_3()
            .children(nodes)
    }

    #[allow(clippy::too_many_arguments)]
    fn tier_hosts(
        &self,
        look: &Look,
        palette: &Palette,
        hosts: &[HostNode],
        state: &State,
        related: Option<&HashSet<NodeKey>>,
        bounds_map: &NodeBounds,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        if hosts.is_empty() {
            return div()
                .flex()
                .justify_center()
                .py_3()
                .text_size(look.small())
                .text_color(rgb(theme.muted))
                .child(fl!("devices-overview-net-no-hosts"));
        }

        let nodes = hosts.iter().map(|host| {
            let key = NodeKey::Host(host.id.clone());
            let selected = state.selected.as_ref() == Some(&key);
            let dimmed = related.is_some_and(|set| !set.contains(&key));
            let (icon, tile_bg, tile_fg) = match host.fleet {
                FleetRole::Member { .. } => {
                    ("icons/computer.svg", palette.icon_tile, theme.primary())
                }
                FleetRole::SharedSheprd => {
                    ("icons/devices.svg", palette.icon_tile, theme.primary())
                }
                FleetRole::SharedAgent | FleetRole::None => {
                    ("icons/terminal.svg", theme.active, theme.subtext())
                }
            };
            let badge = host_role_badge(theme, palette, &host.fleet, px(look.ui.size - 3.));
            let sub = host_node_subtitle(host);
            let dot = host_color(host.link, palette, theme);
            self.node_card(
                look,
                format!("devices-net-node-host-{}", host.id),
                key,
                icon,
                tile_bg,
                tile_fg,
                host.label.clone(),
                sub,
                badge,
                dot,
                false,
                false,
                selected,
                dimmed,
                bounds_map,
                slot,
                tab_id,
                cx,
            )
        });

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_3()
            .children(nodes)
    }

    #[allow(clippy::too_many_arguments)]
    fn node_card(
        &self,
        look: &Look,
        selector: String,
        key: NodeKey,
        icon: &'static str,
        tile_bg: u32,
        tile_fg: u32,
        title: String,
        subtitle: String,
        badge: Option<Div>,
        dot: (u32, bool),
        accented: bool,
        pill_shape: bool,
        selected: bool,
        dimmed: bool,
        bounds_map: &NodeBounds,
        slot: Slot,
        tab_id: TabId,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let palette = Palette::of(theme);
        let bg = if accented {
            palette.accent_surface
        } else {
            theme.surface
        };
        let border = if selected {
            theme.primary()
        } else if accented {
            palette.accent_border
        } else {
            theme.active
        };
        let tracker_map = bounds_map.clone();
        let tracker_key = key.clone();
        let click_key = key;
        let radius = if pill_shape { px(999.) } else { px(11.) };
        let sel = slot.selector(&selector);

        div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(9.))
            .min_w(if pill_shape { px(148.) } else { px(164.) })
            .max_w(px(240.))
            .px(if pill_shape { px(12.) } else { px(11.) })
            .py(if pill_shape { px(6.) } else { px(8.) })
            .rounded(radius)
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .cursor_pointer()
            .when(dimmed, |el| el.opacity(0.35))
            .hover(|style| style.border_color(rgb(palette.accent_border)))
            .child(
                // Record this node's laid-out bounds during prepaint so the
                // background canvas paints exact edges on the very same frame.
                canvas(
                    move |bounds, _, _| {
                        tracker_map.borrow_mut().insert(tracker_key.clone(), bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(
                div()
                    .flex_none()
                    .size(if pill_shape { px(22.) } else { px(26.) })
                    .rounded(if pill_shape { px(999.) } else { px(7.) })
                    .bg(rgb(tile_bg))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg()
                            .path(icon)
                            .size(if pill_shape { px(12.) } else { px(14.) })
                            .text_color(rgb(tile_fg)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme.foreground))
                                    .child(title),
                            )
                            .children(badge),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(look.ui.size - 2.))
                            .text_color(rgb(theme.subtext()))
                            .child(subtitle),
                    ),
            )
            .child(status_dot(dot.0, dot.1))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    if page.network.selected.as_ref() == Some(&click_key) {
                        page.network.selected = None;
                    } else {
                        page.network.selected = Some(click_key.clone());
                    }
                    cx.notify();
                }
            }))
    }
}

/// Legend and visibility toggles above the topology canvas.
fn canvas_toolbar(
    look: &Look,
    palette: &Palette,
    state: &State,
    snapshot: &NetworkSnapshot,
    slot: Slot,
    tab_id: TabId,
    cx: &mut Context<SheprdWindow>,
) -> Div {
    let theme = look.theme;
    let legend_line = |color: u32, dashed: bool, label: String| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(if dashed {
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(div().w(px(5.)).h(px(2.)).rounded_full().bg(rgb(color)))
                    .child(div().w(px(5.)).h(px(2.)).rounded_full().bg(rgb(color)))
                    .child(div().w(px(4.)).h(px(2.)).rounded_full().bg(rgb(color)))
            } else {
                div().w(px(16.)).h(px(2.)).rounded_full().bg(rgb(color))
            })
            .child(label)
    };
    let has_standby = snapshot.relays.iter().any(|r| r.state.is_standby());
    let has_fleet = snapshot.hosts.iter().any(|h| h.fleet.is_member());
    let chip = |key: &'static str, label: String, on: bool, toggle_fleet: bool| {
        div()
            .id(SharedString::from(slot.selector(key)))
            .debug_selector(move || slot.selector(key))
            .px(px(9.))
            .py(px(3.))
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .text_size(px(look.ui.size - 2.))
            .when(on, |el| {
                el.bg(rgb(palette.accent_surface))
                    .border_color(rgb(palette.accent_border))
                    .text_color(rgb(theme.primary()))
            })
            .when(!on, |el| {
                el.bg(rgb(theme.surface))
                    .border_color(rgb(theme.active))
                    .text_color(rgb(theme.subtext()))
                    .hover(|s| s.text_color(rgb(theme.foreground)))
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&tab_id) {
                    if toggle_fleet {
                        page.network.show_fleet_links = !page.network.show_fleet_links;
                    } else {
                        page.network.show_standby_relays = !page.network.show_standby_relays;
                    }
                    cx.notify();
                }
            }))
    };

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(corners::CONTROL))
                .border_1()
                .border_color(rgb(theme.active))
                .bg(rgb(theme.surface))
                .text_size(px(look.ui.size - 2.))
                .text_color(rgb(theme.subtext()))
                .child(legend_line(
                    palette.direct,
                    false,
                    fl!("devices-overview-net-legend-direct"),
                ))
                .child(legend_line(
                    palette.relay,
                    false,
                    fl!("devices-overview-net-legend-relay"),
                ))
                .child(legend_line(
                    palette.fleet,
                    true,
                    fl!("devices-overview-net-legend-fleet"),
                ))
                .child(legend_line(
                    theme.muted,
                    true,
                    fl!("devices-overview-net-legend-standby"),
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(has_fleet, |row| {
                    row.child(chip(
                        "devices-net-toggle-fleet",
                        fl!("devices-overview-net-toggle-fleet"),
                        state.show_fleet_links,
                        true,
                    ))
                })
                .when(has_standby, |row| {
                    row.child(chip(
                        "devices-net-toggle-standby",
                        fl!("devices-overview-net-toggle-standby"),
                        state.show_standby_relays,
                        false,
                    ))
                }),
        )
}

/// Paints the subtle dot-grid background and every topology edge behind the
/// laid-out node cards.
#[allow(clippy::too_many_arguments)]
fn paint_stage_backdrop(
    bounds_map: NodeBounds,
    edges: Vec<Edge>,
    related: Option<HashSet<NodeKey>>,
    has_selection: bool,
    dot_color: u32,
    direct_color: u32,
    relay_color: u32,
    fleet_color: u32,
    offline_color: u32,
    muted_color: u32,
) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            paint_dot_grid(bounds, dot_color, window);
            let nodes = bounds_map.borrow();
            for edge in &edges {
                let (Some(a), Some(b)) = (nodes.get(&edge.from), nodes.get(&edge.to)) else {
                    continue;
                };
                let highlighted = related
                    .as_ref()
                    .is_none_or(|set| set.contains(&edge.from) && set.contains(&edge.to));
                let alpha = if !highlighted {
                    0.16
                } else if edge.kind == EdgeKind::Standby {
                    0.55
                } else {
                    0.9
                };
                let width = if highlighted && has_selection {
                    2.25
                } else if edge.kind == EdgeKind::Standby {
                    1.25
                } else {
                    1.65
                };
                let base_color = match edge.kind {
                    EdgeKind::Direct => direct_color,
                    EdgeKind::RelayTunnel => relay_color,
                    EdgeKind::FleetLink => fleet_color,
                    EdgeKind::Standby => muted_color,
                    EdgeKind::Offline => offline_color,
                };
                let color = rgba((base_color << 8) | ((alpha * 255.) as u32));
                let mut builder = PathBuilder::stroke(px(width));
                builder = match edge.kind {
                    EdgeKind::FleetLink => builder.dash_array(&[px(5.), px(5.)]),
                    EdgeKind::Standby => builder.dash_array(&[px(2.), px(4.)]),
                    EdgeKind::Direct | EdgeKind::RelayTunnel | EdgeKind::Offline => builder,
                };
                build_edge_path(&mut builder, *a, *b, edge.kind);
                if let Ok(path) = builder.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

fn paint_dot_grid(bounds: Bounds<Pixels>, color: u32, window: &mut Window) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0. || height <= 0. {
        return;
    }
    let cols = ((width / DOT_SPACING) as usize).min(120);
    let rows = ((height / DOT_SPACING) as usize).min(80);
    let diameter = px(DOT_RADIUS * 2.);
    let radius = px(DOT_RADIUS);
    for row in 0..rows {
        let y = bounds.origin.y + px(row as f32 * DOT_SPACING + 8.);
        for col in 0..cols {
            let x = bounds.origin.x + px(col as f32 * DOT_SPACING + 8.);
            window.paint_quad(
                fill(
                    Bounds::new(point(x, y), size(diameter, diameter)),
                    rgb(color),
                )
                .corner_radii(radius),
            );
        }
    }
}

fn build_edge_path(
    builder: &mut PathBuilder,
    a: Bounds<Pixels>,
    b: Bounds<Pixels>,
    kind: EdgeKind,
) {
    let a_cx = a.origin.x + a.size.width / 2.;
    let a_cy = a.origin.y + a.size.height / 2.;
    let b_cx = b.origin.x + b.size.width / 2.;
    let b_cy = b.origin.y + b.size.height / 2.;

    // Same horizontal row (e.g. Fleet sync link between sibling computers, or
    // phone directly beside This Mac): connect facing left/right edges.
    if (f32::from(a_cy) - f32::from(b_cy)).abs() < 24. {
        let (x1, x2) = if a_cx < b_cx {
            (a.right(), b.left())
        } else {
            (a.left(), b.right())
        };
        let y = px((f32::from(a_cy) + f32::from(b_cy)) / 2.);
        builder.move_to(point(x1, y));
        builder.line_to(point(x2, y));
        return;
    }

    let (top_box, bottom_box) = if a_cy < b_cy { (a, b) } else { (b, a) };
    let start = point(top_box.origin.x + top_box.size.width / 2., top_box.bottom());
    let end = point(
        bottom_box.origin.x + bottom_box.size.width / 2.,
        bottom_box.top(),
    );
    let dy = f32::from(end.y - start.y);

    // Direct lines that leap across the middle Relay tier arc slightly outward
    // so they visually bypass the relay pills.
    if kind == EdgeKind::Direct && dy > 110. {
        let dx = f32::from(end.x - start.x);
        let bow = if dx < 0. { -46. } else { 46. };
        let ctrl = point(
            px((f32::from(start.x) + f32::from(end.x)) / 2. + bow),
            px((f32::from(start.y) + f32::from(end.y)) / 2.),
        );
        builder.move_to(start);
        builder.curve_to(end, ctrl);
        return;
    }

    let mid_y = px((f32::from(start.y) + f32::from(end.y)) / 2.);
    builder.move_to(start);
    builder.cubic_bezier_to(end, point(start.x, mid_y), point(end.x, mid_y));
}
