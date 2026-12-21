//! Choosing how Sheprd connects to a saved SSH host: Auto (the first
//! that answers of Local, SSH, Relay, and Tailscale) or pinned to a route.

use super::HostMenu;
use crate::{
    SheprdWindow,
    endpoint::routes::{RouteProbe, RouteSelection, route_kind_label},
    i18n::fl,
    menu::Page,
};
use gpui::{prelude::*, *};

pub(crate) struct DeviceRoutePicker {
    selected: Option<usize>,
}

impl SheprdWindow {
    pub(crate) fn open_device_routes(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.menu.host.as_ref().map(|host| host.id.clone()) else {
            return;
        };
        if let Some(host) = &mut self.menu.host {
            host.route_picker = Some(DeviceRoutePicker { selected: None });
        }
        self.menu.page = Some(Page::DeviceRoute);
        self.probe_host_routes(&id, false);
        cx.notify();
    }

    fn route_row_count(&self) -> usize {
        let Some(id) = self.menu.host.as_ref().map(|host| host.id.as_str()) else {
            return 0;
        };
        let candidates = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == id)
            .and_then(|endpoint| endpoint.routes.as_ref())
            .map_or(0, |routes| routes.candidates.len());
        // Row 0 is Auto, followed by each candidate route.
        1 + candidates
    }

    fn choose_device_route(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(id) = self.menu.host.as_ref().map(|host| host.id.clone()) else {
            return;
        };
        let selection = if index == 0 {
            RouteSelection::Auto
        } else {
            let Some(target) = self
                .endpoints
                .iter()
                .find(|endpoint| endpoint.id == id)
                .and_then(|endpoint| endpoint.routes.as_ref())
                .and_then(|routes| routes.candidates.get(index - 1))
                .map(|entry| entry.target.clone())
            else {
                return;
            };
            RouteSelection::Pinned(target)
        };
        self.set_host_route_selection(&id, selection, cx);
    }

    pub(in crate::menu) fn device_route_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .menu
            .host
            .as_ref()
            .and_then(|host| host.route_picker.as_ref())
            .is_none()
        {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                cx.stop_propagation();
                window.prevent_default();
                self.dismiss_menu(window, cx);
            }
            key @ ("up" | "down") => {
                cx.stop_propagation();
                window.prevent_default();
                let count = self.route_row_count();
                if let Some(picker) = self
                    .menu
                    .host
                    .as_mut()
                    .and_then(|host| host.route_picker.as_mut())
                {
                    picker.selected = (count > 0).then(|| match (picker.selected, key) {
                        (None, "up") => count - 1,
                        (None, _) => 0,
                        (Some(index), "up") => (index + count - 1) % count,
                        (Some(index), _) => (index + 1) % count,
                    });
                }
                cx.notify();
            }
            "enter" => {
                cx.stop_propagation();
                window.prevent_default();
                if let Some(index) = self
                    .menu
                    .host
                    .as_ref()
                    .and_then(|host| host.route_picker.as_ref())
                    .and_then(|picker| picker.selected)
                {
                    self.choose_device_route(index, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn render_device_routes(&self, host: &HostMenu, cx: &mut Context<Self>) -> Div {
        let theme = &self.theme;
        let font = &self.config.ui;
        let selected = host
            .route_picker
            .as_ref()
            .and_then(|picker| picker.selected);
        let routes = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == host.id)
            .and_then(|endpoint| endpoint.routes.as_ref());
        let endpoint_id = host.id.clone();

        let mut body = div()
            .debug_selector(|| "device-routes".into())
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w(px(280.));

        let probing = routes.is_some_and(|routes| routes.probing);
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .pt(px(4.))
                .pb(px(8.))
                .border_b_1()
                .border_color(rgb(theme.active))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(fl!("host-menu-route-title", device = host.label.as_str())),
                )
                .child(
                    div()
                        .id("device-route-recheck")
                        .debug_selector(|| "device-route-recheck".into())
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(crate::config::corners::CONTROL))
                        .text_size(px(font.size * 0.85))
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|row| row.bg(rgb(theme.active)).text_color(rgb(theme.foreground)))
                        .child(if probing {
                            fl!("host-menu-route-probing")
                        } else {
                            fl!("host-menu-route-recheck")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.probe_host_routes(&endpoint_id, true);
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("device-route-close")
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(crate::config::corners::CONTROL))
                        .text_size(px(font.size * 0.85))
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|row| row.bg(rgb(theme.active)).text_color(rgb(theme.foreground)))
                        .child(fl!("host-menu-close"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_menu(window, cx);
                        })),
                ),
        );

        let Some(routes) = routes else {
            return body;
        };

        let is_auto = matches!(routes.selection, RouteSelection::Auto);
        let active_summary = routes.active_badge();
        body = body.child(
            div()
                .id("device-route-auto")
                .debug_selector(|| "device-route-auto".into())
                .px(px(8.))
                .py(px(6.))
                .rounded(px(crate::config::corners::CONTROL))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .when(selected == Some(0), |row| row.bg(rgb(theme.active)))
                .hover(|row| row.bg(rgb(theme.active)))
                .child(check_slot(is_auto, font.size, theme.foreground))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .font_weight(if is_auto {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(fl!("host-menu-route-auto")),
                        )
                        .child(
                            div()
                                .text_size(px(font.size * 0.85))
                                .text_color(rgb(theme.muted))
                                .truncate()
                                .child(fl!("host-menu-route-using", route = active_summary)),
                        ),
                )
                .on_hover(cx.listener(|this, hovered, _, cx| {
                    if *hovered
                        && let Some(picker) = this
                            .menu
                            .host
                            .as_mut()
                            .and_then(|host| host.route_picker.as_mut())
                    {
                        picker.selected = Some(0);
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.choose_device_route(0, cx);
                })),
        );

        for (index, entry) in routes.candidates.iter().enumerate() {
            let row_index = index + 1;
            let pinned = matches!(&routes.selection, RouteSelection::Pinned(target) if target == &entry.target);
            let active = entry.target == routes.active;
            let kind_label = route_kind_label(entry.kind, entry.detail.as_deref());
            let ping_text = match entry.probe {
                RouteProbe::Reachable { rtt_ms } => fl!("host-menu-route-ping", ms = rtt_ms),
                RouteProbe::Probing => fl!("host-menu-route-probing"),
                RouteProbe::Unreachable => fl!("host-menu-route-offline"),
                RouteProbe::Unknown => fl!("host-menu-route-unknown"),
            };
            body = body.child(
                div()
                    .id(("device-route-row", index))
                    .debug_selector(move || format!("device-route-{index}"))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(crate::config::corners::CONTROL))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(selected == Some(row_index), |row| row.bg(rgb(theme.active)))
                    .hover(|row| row.bg(rgb(theme.active)))
                    .child(check_slot(pinned, font.size, theme.foreground))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .font_weight(if active {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .truncate()
                                            .child(kind_label),
                                    )
                                    .when(active, |row| {
                                        row.child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(crate::config::corners::SMALL))
                                                .bg(rgb(theme.active))
                                                .text_size(px(font.size * 0.78))
                                                .text_color(rgb(theme.foreground))
                                                .child(fl!("host-menu-route-active")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(font.size * 0.85))
                                    .text_color(rgb(theme.muted))
                                    .truncate()
                                    .child(entry.target.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(font.size * 0.85))
                            .text_color(rgb(theme.muted))
                            .child(ping_text),
                    )
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered
                            && let Some(picker) = this
                                .menu
                                .host
                                .as_mut()
                                .and_then(|host| host.route_picker.as_mut())
                        {
                            picker.selected = Some(row_index);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_device_route(row_index, cx);
                    })),
            );
        }
        body
    }
}

fn check_slot(checked: bool, font_size: f32, color: u32) -> Div {
    let size = (font_size * 0.95).round();
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |slot| {
            slot.child(
                svg()
                    .path("icons/check.svg")
                    .size_full()
                    .text_color(rgb(color)),
            )
        })
}
