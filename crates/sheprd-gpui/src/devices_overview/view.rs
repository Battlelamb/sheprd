//! Drawing an overview tab: its header and search, the activity chart, the
//! totals, and the device table, all from state the tick prepared.

use super::{Device, Link, Tally, chart, table};
use crate::i18n::fl;
use crate::{
    SheprdWindow,
    browser::{Slot, Tab},
    config::{Theme, corners},
    fonts::StyledFont,
    sidebar::Indicators,
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;

/// What every part of the page, and the device picker's activity card,
/// draws with.
pub(crate) struct Look<'a> {
    pub theme: &'a Theme,
    pub ui: &'a crate::config::FontConfig,
    pub mono: &'a crate::config::FontConfig,
    pub indicators: Indicators,
}

impl Look<'_> {
    pub fn small(&self) -> Pixels {
        px(self.ui.size - 1.)
    }

    pub fn status(&self, status: AgentStatus) -> u32 {
        self.indicators.color(status)
    }

    /// Numbers, sizes and addresses, in the terminal face.
    pub fn mono(&self, text: impl Into<SharedString>) -> Div {
        div()
            .text_font(self.mono)
            .text_size(px(self.mono.size - 1.))
            .text_color(rgb(self.theme.muted))
            .whitespace_nowrap()
            .child(text.into())
    }

    /// A status dot as the sidebar draws it: idle hollow, the rest filled.
    pub fn dot(&self, status: AgentStatus) -> Div {
        let color = self.status(status);
        let dot = div().flex_none().size(px(7.)).rounded_full();
        if status == AgentStatus::Idle {
            dot.border_1().border_color(rgb(color))
        } else {
            dot.bg(rgb(color))
        }
    }

    pub fn link(&self, link: Link) -> Div {
        div()
            .flex_none()
            .size(px(7.))
            .rounded_full()
            .bg(rgb(match link {
                Link::Online => crate::menu::online(self.theme),
                Link::Connecting => self.status(AgentStatus::Working),
                Link::Offline | Link::Disabled => self.theme.muted,
            }))
    }

    pub fn panel(&self) -> Div {
        div()
            .flex_none()
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(self.theme.active))
            .bg(rgb(self.theme.surface))
            .overflow_hidden()
    }

    pub fn title(&self, title: String, count: usize) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(self.mono(count.to_string()))
    }

    pub fn legend(&self) -> Div {
        let item = |status: AgentStatus, label: String| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(self.dot(status))
                .child(label)
        };
        div()
            .flex()
            .flex_wrap()
            .gap_3()
            .text_size(self.small())
            .text_color(rgb(self.theme.subtext()))
            .child(item(
                AgentStatus::Working,
                fl!("devices-overview-legend-working"),
            ))
            .child(item(
                AgentStatus::Blocked,
                fl!("devices-overview-legend-blocked"),
            ))
            .child(item(AgentStatus::Done, fl!("devices-overview-legend-done")))
            .child(item(AgentStatus::Idle, fl!("devices-overview-legend-idle")))
    }
}

impl SheprdWindow {
    /// The theme, faces, and the sidebar's own status colours.
    pub(crate) fn overview_look(&self, cx: &App) -> Look<'_> {
        Look {
            theme: &self.theme,
            ui: &self.config.ui,
            mono: &self.config.terminal,
            indicators: Indicators::new(
                self.settings.shared.as_ref(),
                self.config.status_icons,
                self.config.edge_rail,
                matches!(
                    cx.window_appearance(),
                    WindowAppearance::Light | WindowAppearance::VibrantLight
                ),
                &self.theme,
            ),
        }
    }

    /// An overview tab, drawn in `slot` where a page would be.
    pub(crate) fn render_devices_tab(
        &self,
        slot: Slot,
        tab: &Tab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = tab.id;
        let Some(page) = self.devices_overview.pages.get(&id) else {
            return div()
                .id(SharedString::from(slot.selector("devices-loading")))
                .size_full()
                .into_any_element();
        };
        let look = self.overview_look(cx);
        let devices = self.overview_devices();
        let query = page.search.read(cx).text().to_owned();
        let shown: Vec<&Device> = devices
            .iter()
            .filter(|device| device.matches(&query))
            .collect();
        let network_snapshot = self.network_snapshot(&devices, &query, cx);
        let section = page.network.section;
        let focus = page.focus.clone();
        let search_focus = page.search.read(cx).focus.clone();
        let section_tabs =
            self.render_section_tabs(&look, &network_snapshot, section, slot, id, cx);
        let content = match section {
            super::network::Section::Overview => div()
                .flex()
                .flex_col()
                .gap_5()
                .child(chart::activity(
                    &look,
                    &self.devices_overview.history,
                    &shown,
                    Tally::sum(&devices),
                    page.lanes,
                    slot,
                    id,
                    cx,
                ))
                .child(totals(&look, &devices))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_3()
                                .child(look.title(fl!("devices-overview-devices"), shown.len()))
                                .child(div().flex_1())
                                .child(look.legend())
                                .children(view_switch(&look, page.map_shown, slot, id, cx)),
                        )
                        .child(self.devices_body(&look, &shown, page, slot, id, cx)),
                ),
            super::network::Section::Network => {
                self.render_network_section(&look, &network_snapshot, &page.network, slot, id, cx)
            }
            super::network::Section::Pairing => {
                self.render_pairing_section(&look, &network_snapshot, slot, cx)
            }
        };
        div()
            .id(SharedString::from(slot.selector("devices-tab")))
            .debug_selector(move || slot.selector("devices-tab"))
            .size_full()
            .min_w_0()
            .track_focus(&focus)
            .bg(rgb(look.theme.background))
            .text_color(rgb(look.theme.foreground))
            .text_font(look.ui)
            .text_size(px(look.ui.size))
            // The page holds the keyboard while used, so typing never reaches
            // a terminal in another group.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, window, cx| {
                    if !search_focus.is_focused(window) {
                        window.focus(&focus, cx);
                    }
                }),
            )
            .child(
                div()
                    .id(SharedString::from(slot.selector("devices-scroll")))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&page.scroll)
                    .child(
                        div()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_5()
                            .child(self.overview_header(&look, &devices, page, cx))
                            .child(section_tabs)
                            .child(content),
                    ),
            )
            .into_any_element()
    }

    /// The devices as a table, or as the host map when the tab shows it.
    fn devices_body(
        &self,
        look: &Look,
        shown: &[&Device],
        page: &super::Page,
        slot: Slot,
        id: crate::browser::TabId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(feature = "diagram")]
        if page.map_shown {
            return self.host_map(look, shown, &page.map, slot);
        }
        table::devices(
            look,
            shown,
            &self.system_load,
            slot,
            id,
            &page.expanded,
            self.config.gpu_sampled(),
            cx,
        )
        .into_any_element()
    }

    fn overview_header(
        &self,
        look: &Look,
        devices: &[Device],
        page: &super::Page,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let agents = Tally::sum(devices).total();
        let unavailable = self.device_setup_unavailable();
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(look.ui.size + 7.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(fl!("devices-overview-title")),
                    )
                    .child(div().text_color(rgb(theme.subtext())).child(fl!(
                        "devices-overview-summary",
                        devices = devices.len(),
                        agents = agents
                    ))),
            )
            // The field gives way before the button wraps under the title.
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .max_w(px(320.))
                    .child(page.search.clone()),
            )
            .child(
                div()
                    .id("devices-add")
                    .debug_selector(|| "devices-add".into())
                    .flex_none()
                    .px_3()
                    .py_1()
                    .rounded(px(corners::CONTROL))
                    .bg(rgb(theme.primary()))
                    .text_color(rgb(theme.text_on(theme.primary())))
                    .child(fl!("devices-overview-add-device"))
                    .when_some(unavailable, |button, reason| {
                        let (foreground, surface) = (theme.foreground, theme.surface);
                        button.opacity(0.5).tooltip(move |_, cx| {
                            cx.new(|_| crate::usage::Hint {
                                text: reason.into(),
                                foreground,
                                surface,
                            })
                            .into()
                        })
                    })
                    .when(unavailable.is_none(), |button| {
                        button
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_device_setup(window, cx);
                            }))
                    }),
            )
    }
}

/// Working, blocked, and idle agents on every device, and how many devices
/// are online.
fn totals(look: &Look, devices: &[Device]) -> Div {
    let theme = look.theme;
    let tally = Tally::sum(devices);
    let online = devices
        .iter()
        .filter(|device| device.link == Link::Online)
        .count();
    let unreachable = devices
        .iter()
        .filter(|device| matches!(device.link, Link::Offline | Link::Connecting))
        .count();
    let cells: [(String, String, String, Option<AgentStatus>); 4] = [
        (
            fl!("devices-overview-working"),
            tally.working.to_string(),
            fl!("devices-overview-working-of", total = tally.total()),
            Some(AgentStatus::Working),
        ),
        (
            fl!("devices-overview-blocked"),
            tally.blocked.to_string(),
            fl!("devices-overview-waiting"),
            Some(AgentStatus::Blocked),
        ),
        (
            fl!("devices-overview-idle-or-done"),
            (tally.idle + tally.done).to_string(),
            fl!("devices-overview-ready"),
            Some(AgentStatus::Idle),
        ),
        (
            fl!("devices-overview-online"),
            format!("{online}/{}", devices.len()),
            if unreachable == 0 {
                fl!("devices-overview-all-reachable")
            } else {
                fl!("devices-overview-not-connected", count = unreachable)
            },
            None,
        ),
    ];
    look.panel()
        .debug_selector(|| "devices-totals".into())
        .flex()
        .flex_wrap()
        .children(
            cells
                .into_iter()
                .enumerate()
                .map(|(index, (title, value, detail, status))| {
                    div()
                        .flex_1()
                        // Narrow enough that all four share a row in a
                        // narrow tab; the detail line truncates first.
                        .min_w(px(100.))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(index > 0, |cell| {
                            cell.border_l_1().border_color(rgb(theme.active))
                        })
                        .child(
                            div()
                                .text_size(look.small())
                                .text_color(rgb(theme.subtext()))
                                .child(title),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when_some(status, |row, status| row.child(look.dot(status)))
                                .child(
                                    div()
                                        .text_size(px(look.ui.size + 9.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(value),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(look.small())
                                .text_color(rgb(theme.muted))
                                .child(detail),
                        )
                }),
        )
}

/// Table | Map, choosing how the devices show; nothing without the map.
fn view_switch(
    look: &Look,
    map: bool,
    slot: Slot,
    id: crate::browser::TabId,
    cx: &mut Context<SheprdWindow>,
) -> Option<Div> {
    if !cfg!(feature = "diagram") {
        return None;
    }
    let theme = look.theme;
    let option = |key: &'static str, label: String, on: bool, show_map: bool| {
        div()
            .id(SharedString::from(slot.selector(key)))
            .debug_selector(move || slot.selector(key))
            .px_2()
            .py(px(1.))
            .rounded(px(corners::CONTROL))
            .cursor_pointer()
            .when(on, |option| {
                option
                    .bg(rgb(theme.active))
                    .text_color(rgb(theme.foreground))
            })
            .when(!on, |option| {
                option.hover(|style| style.text_color(rgb(theme.foreground)))
            })
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = this.devices_overview.pages.get_mut(&id) {
                    page.map_shown = show_map;
                    cx.notify();
                }
            }))
    };
    Some(
        div()
            .flex()
            .gap_1()
            .p(px(2.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .text_size(look.small())
            .text_color(rgb(theme.subtext()))
            .child(option(
                "devices-view-table",
                fl!("devices-overview-view-table"),
                !map,
                false,
            ))
            .child(option(
                "devices-view-map",
                fl!("devices-overview-view-map"),
                map,
                true,
            )),
    )
}
