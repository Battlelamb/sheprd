//! The Devices item of the status bar: a dot for every other device the
//! window lists and how many are connected, and on a click the ones that are
//! not: an unreachable one a click away from its reconnect card, a paused
//! one a click away from resuming.

use crate::{SheprdWindow, devices_overview::Link, direction::Logical, i18n::fl};
use gpui::{prelude::*, *};

/// Dots drawn before the count; more devices share the count alone.
const DOTS: usize = 16;
/// The tallest the list of waiting devices grows before it scrolls, so the
/// heading and the overview link stay in reach.
const LIST_HEIGHT: f32 = 320.;

impl SheprdWindow {
    /// Every device but this computer, by endpoint index, with its link.
    pub(crate) fn host_links(&self) -> Vec<(usize, Link)> {
        (1..self.endpoints.len())
            .map(|index| {
                let enabled = self.endpoints[index].enabled;
                let reached = self.endpoint_online(index);
                (index, Link::of(enabled, reached, self.live_at(index)))
            })
            .collect()
    }

    fn link_color(&self, link: Link) -> u32 {
        let theme = &self.theme;
        match link {
            Link::Online => crate::menu::online(theme),
            Link::Connecting => theme.ink(theme.palette[3]),
            Link::Offline => theme.ink(theme.palette[1]),
            Link::Disabled => theme.muted,
        }
    }

    /// The item, while it is on and the window lists two or more other
    /// devices.
    pub(super) fn render_hosts_status(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        if !self.config.status_bar.hosts {
            return None;
        }
        let links = self.host_links();
        if links.len() < 2 {
            return None;
        }
        let counted = links.iter().filter(|(_, link)| *link != Link::Disabled);
        let total = counted.clone().count();
        let online = counted.filter(|(_, link)| *link == Link::Online).count();
        let summary = fl!("status-bar-hosts-summary", online = online, total = total);
        let dots = links.iter().take(DOTS).map(|(_, link)| {
            div()
                .flex_none()
                .size(px(5.))
                .rounded_full()
                .bg(rgb(self.link_color(*link)))
        });
        Some(
            div()
                .id("hosts-status")
                .debug_selector(|| "hosts-status".into())
                .role(Role::Button)
                .aria_label(summary.clone())
                .map(|control| {
                    self.chrome_stop(crate::window::chrome_focus::Region::StatusBar, control)
                })
                .relative()
                .flex_none()
                .row()
                .items_center()
                .gap(px(5.))
                .px(px(8.))
                .h_full()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(self.theme.active)))
                .when(!self.hosts_popover, |chip| chip.tooltip(self.hint(summary)))
                .child(div().row().gap(px(2.)).children(dots))
                .child(format!("{online}/{total}"))
                // On press, with the state this frame drew: a press on the
                // item while open also closes the popover as a press outside
                // it, and must not open it again.
                .on_mouse_down(MouseButton::Left, {
                    let open = self.hosts_popover;
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.hosts_popover = !open;
                        cx.notify();
                    })
                })
                .when(self.hosts_popover, |chip| {
                    chip.child(
                        deferred(
                            anchored()
                                .anchor(Anchor::BottomLeft)
                                .snap_to_window_with_margin(px(8.))
                                .child(crate::motion::pop_in(
                                    self.hosts_popover(&links, online, total, cx),
                                    "hosts-popover",
                                )),
                        )
                        .with_priority(1),
                    )
                }),
        )
    }

    fn hosts_popover(
        &self,
        links: &[(usize, Link)],
        online: usize,
        total: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let waiting: Vec<_> = links
            .iter()
            .filter(|(_, link)| *link != Link::Online)
            .map(|(index, link)| self.waiting_host(*index, *link, cx))
            .collect();
        div()
            .id("hosts-popover")
            .debug_selector(|| "hosts-popover".into())
            .occlude()
            .mb_1()
            .w(px(300.))
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(crate::config::corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.hosts_popover = false;
                cx.notify();
            }))
            .child(div().px_1().font_weight(FontWeight::SEMIBOLD).child(fl!(
                "status-bar-hosts-summary",
                online = online,
                total = total
            )))
            .when(waiting.is_empty(), |panel| {
                panel.child(
                    div()
                        .px_1()
                        .text_color(rgb(theme.subtext()))
                        .child(fl!("status-bar-hosts-all-connected")),
                )
            })
            .when(!waiting.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("hosts-popover-list")
                        .debug_selector(|| "hosts-popover-list".into())
                        .flex()
                        .flex_col()
                        .max_h(px(LIST_HEIGHT))
                        .overflow_y_scroll()
                        .children(waiting),
                )
            })
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .id("hosts-popover-overview")
                            .debug_selector(|| "hosts-popover-overview".into())
                            .px_1()
                            .py(px(2.))
                            .rounded(px(crate::config::corners::CONTROL))
                            .cursor_pointer()
                            .text_color(rgb(theme.primary()))
                            .hover(|style| style.bg(rgb(theme.active)))
                            .child(fl!("status-bar-hosts-overview"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.hosts_popover = false;
                                this.open_devices_overview(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("hosts-popover-network")
                            .debug_selector(|| "hosts-popover-network".into())
                            .px_1()
                            .py(px(2.))
                            .rounded(px(crate::config::corners::CONTROL))
                            .cursor_pointer()
                            .text_color(rgb(theme.primary()))
                            .hover(|style| style.bg(rgb(theme.active)))
                            .child(fl!("status-bar-hosts-network"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.hosts_popover = false;
                                this.open_devices_network(window, cx);
                            })),
                    ),
            )
    }

    /// A device not connected: its name and why. A click shows an
    /// unreachable one, with its reconnect card, and resumes a paused one;
    /// a paused device this window cannot resume is only listed.
    fn waiting_host(&self, index: usize, link: Link, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let endpoint = &self.endpoints[index];
        let paused = link == Link::Disabled;
        let resumable = paused && self.device_pausable(&endpoint.id);
        let why = match link {
            Link::Disabled if resumable => fl!("status-bar-hosts-resume"),
            Link::Disabled => fl!("devices-overview-disabled"),
            Link::Connecting => fl!("devices-overview-connecting"),
            Link::Offline | Link::Online => endpoint
                .outage()
                .map(|why| crate::truncate::one_line(why, 120))
                .unwrap_or_else(|| fl!("devices-overview-offline")),
        };
        let id = endpoint.id.clone();
        div()
            .id(("hosts-popover-row", index))
            .debug_selector(move || format!("hosts-popover-row-{index}"))
            .row()
            .items_center()
            .gap_2()
            .px_1()
            .py(px(2.))
            .rounded(px(crate::config::corners::CONTROL))
            .when(!paused || resumable, |row| {
                row.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
            })
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(rgb(self.link_color(link))),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(130.))
                    .truncate()
                    .child(endpoint.label.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.subtext()))
                    .child(why),
            )
            .when(!paused || resumable, |row| {
                row.on_click(cx.listener(move |this, _, window, cx| {
                    this.hosts_popover = false;
                    if paused {
                        this.set_device_paused(&id, false, cx);
                    } else if this.select_endpoint(&id, cx) && this.activity_section().is_some() {
                        // An activity page covers the reconnect card.
                        this.show_activity_panel(
                            crate::sidebar::ActivityPanel::Workspaces,
                            window,
                            cx,
                        );
                    }
                    cx.notify();
                }))
            })
    }
}

#[cfg(test)]
mod tests;
