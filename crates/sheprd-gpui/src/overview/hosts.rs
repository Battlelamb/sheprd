//! The Overview's top Fleet Strip: every enabled host as a compact horizontal
//! pill with its link dot, agent count, and CPU/MEM summary. Clicking a pill
//! filters the Overview to that host; clicking its info button opens a popover
//! with full CPU, memory, GPU, disk, and listening-port details.

use super::Sections;
use crate::{
    SheprdWindow,
    config::{corners, mix},
    devices_overview::{Device, Link, Look, Tally},
    i18n::fl,
    system_load::{self, CPU_WARN, DISK_WARN, GPU_WARN, MEMORY_WARN, VRAM_WARN},
};
use gpui::{prelude::*, *};

/// Width of the on-demand host detail popover.
const POPOVER_WIDTH: f32 = 290.;
/// Maximum meter bar width inside the popover.
const METER: f32 = 108.;
/// Minimum width of a shrinking meter bar so the fill stays legible even when
/// the terminal font is enlarged.
const METER_MIN: f32 = 24.;
/// Ports a host popover lists; the count says the rest.
const PORTS: usize = 6;
/// Height of a host pill in the Fleet Strip.
const PILL_HEIGHT: f32 = 22.;

impl SheprdWindow {
    /// The compact top Fleet Strip, plus an on-demand popover for whichever
    /// host's info button is open.
    pub(super) fn render_overview_hosts(
        &self,
        look: &Look,
        every: &Sections,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let devices: Vec<Device> = self
            .overview_devices()
            .into_iter()
            .filter(|device| device.link != Link::Disabled)
            .collect();
        let theme = look.theme;
        let chosen = self.overview.host_filter.as_deref();
        let all_on = chosen.is_none();
        let total = every.active_count();

        let mut strip = div()
            .id("overview-hosts")
            .debug_selector(|| "overview-hosts".into())
            .relative()
            .flex_none()
            .px_3()
            .py(px(3.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .text_size(look.small())
            .child(
                div()
                    .flex_none()
                    .pr_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.muted))
                    .child(fl!("overview-hosts")),
            )
            .child(
                div()
                    .id("overview-host-filter-all")
                    .debug_selector(|| "overview-host-filter-all".into())
                    .h(px(PILL_HEIGHT))
                    .px(px(7.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(corners::SMALL))
                    .border_1()
                    .border_color(rgb(if all_on {
                        theme.primary()
                    } else {
                        theme.active
                    }))
                    .bg(rgb(if all_on {
                        theme.primary_wash()
                    } else {
                        theme.background
                    }))
                    .text_color(rgb(if all_on {
                        theme.foreground
                    } else {
                        theme.subtext()
                    }))
                    .when(all_on, |pill| pill.font_weight(FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
                    .child(fl!("overview-filter-all"))
                    .when(total > 0, |pill| pill.child(look.mono(total.to_string())))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choose_overview_host(None, cx);
                    })),
            );

        // Hosts out of reach fold into one pill, unless the page shows one
        // of them alone.
        let offline = |device: &&Device| {
            matches!(device.link, Link::Offline) && chosen != Some(device.id.as_str())
        };
        let folded = devices.iter().filter(offline).count();
        let unfolded = self.overview.offline_open || folded < 2;
        for device in devices.iter().filter(|device| unfolded || !offline(device)) {
            strip = strip.child(self.host_pill(look, device, chosen, cx));
        }
        if folded >= 2 {
            let open = self.overview.offline_open;
            strip = strip.child(
                div()
                    .id("overview-hosts-offline")
                    .debug_selector(|| "overview-hosts-offline".into())
                    .h(px(PILL_HEIGHT))
                    .px(px(7.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .text_color(rgb(theme.muted))
                    .hover(|style| style.bg(rgb(theme.active)))
                    .child(if open {
                        fl!("overview-hosts-offline-hide")
                    } else {
                        fl!("overview-hosts-offline", count = folded)
                    })
                    .child(crate::icons::icon(
                        if open {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        9.,
                        theme.muted,
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.overview.offline_open = !this.overview.offline_open;
                        cx.notify();
                    })),
            );
        }

        let popover =
            self.overview
                .host_popover
                .as_deref()
                .and_then(|id| devices.iter().find(|device| device.id == id))
                .map(|device| {
                    deferred(div().absolute().top(px(30.)).left(px(12.)).child(
                        crate::motion::pop_in(
                            self.host_card(look, device, cx),
                            "overview-host-popover",
                        ),
                    ))
                    .with_priority(1)
                });

        div()
            .relative()
            .flex_none()
            .child(strip)
            .children(popover)
            .into_any_element()
    }

    fn host_pill(
        &self,
        look: &Look,
        device: &Device,
        chosen: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let on = chosen == Some(device.id.as_str());
        let sample = device
            .host
            .as_ref()
            .and_then(|host| self.system_load.get(host))
            .and_then(system_load::Reading::latest);
        let cpu = sample.and_then(|sample| sample.cpu);
        let memory = sample.and_then(|sample| sample.memory.map(|memory| memory.percent()));
        let disk = sample.and_then(|sample| sample.disk.map(|disk| disk.used_percent()));
        let hot = cpu.is_some_and(|v| v >= CPU_WARN)
            || memory.is_some_and(|v| v >= MEMORY_WARN)
            || disk.is_some_and(|v| v >= DISK_WARN);
        let offline = device.link != Link::Online;
        let warn_color = look.status(sheprd_client::protocol::AgentStatus::Working);
        let err_color = look.status(sheprd_client::protocol::AgentStatus::Blocked);

        let (border, bg) = if on {
            (theme.primary(), theme.primary_wash())
        } else if offline {
            (
                mix(theme.background, err_color, 32),
                mix(theme.background, err_color, 8),
            )
        } else if hot {
            (
                mix(theme.background, warn_color, 40),
                mix(theme.background, warn_color, 10),
            )
        } else {
            (theme.active, theme.background)
        };

        // A busy host's load shows as a small CPU bar, its numbers in the
        // host's card; a host out of reach says so.
        let metric = match device.link {
            Link::Online => None,
            Link::Connecting => Some(fl!("overview-connecting")),
            Link::Offline | Link::Disabled => Some(fl!("overview-not-connected")),
        };
        let metric_color = if offline {
            err_color
        } else if hot {
            warn_color
        } else {
            theme.muted
        };
        let cpu_bar = cpu.filter(|_| !offline).map(|cpu| {
            let fill = system_load::severity(cpu, CPU_WARN, theme, theme.ink(theme.palette[2]));
            div()
                .debug_selector({
                    let selector = format!("overview-host-cpu-{}", device.id);
                    move || selector.clone()
                })
                .w(px(24.))
                .h(px(4.))
                .flex_none()
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(theme.active))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(relative(cpu.clamp(0., 100.) / 100.))
                        .bg(rgb(fill)),
                )
        });

        let total = device.tally.total();
        let endpoint = device.id.clone();
        let pop_id = device.id.clone();
        let filter_selector = format!("overview-host-filter-{}", device.id);
        let info_selector = format!("overview-host-{}", device.id);
        let pop_open = self.overview.host_popover.as_deref() == Some(device.id.as_str());

        div()
            .id(SharedString::from(filter_selector.clone()))
            .debug_selector(move || filter_selector.clone())
            .h(px(PILL_HEIGHT))
            .pl(px(7.))
            .pr(px(4.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.))
            .rounded(px(corners::SMALL))
            .border_1()
            .border_color(rgb(border))
            .bg(rgb(bg))
            .text_color(rgb(if on {
                theme.foreground
            } else {
                theme.subtext()
            }))
            .when(on, |pill| pill.font_weight(FontWeight::SEMIBOLD))
            .cursor_pointer()
            .hover(|style| style.border_color(rgb(theme.muted)))
            .child(look.link(device.link))
            .child(div().whitespace_nowrap().child(device.label.clone()))
            .when(total > 0, |pill| pill.child(look.mono(total.to_string())))
            .children(cpu_bar)
            .when_some(metric, |pill, text| {
                pill.child(look.mono(text).text_color(rgb(metric_color)))
            })
            .child(
                div()
                    .id(SharedString::from(info_selector.clone()))
                    .debug_selector(move || info_selector.clone())
                    .size(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(corners::SMALL))
                    .when(pop_open, |btn| btn.bg(rgb(theme.active)))
                    .hover(|style| style.bg(rgb(theme.active)))
                    .child(crate::icons::icon(
                        if pop_open {
                            "icons/chevron-down.svg"
                        } else {
                            "icons/chevron-right.svg"
                        },
                        9.,
                        theme.muted,
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let same = this.overview.host_popover.as_deref() == Some(pop_id.as_str());
                        this.overview.host_popover = (!same).then(|| pop_id.clone());
                        cx.notify();
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let choice = (!on).then(|| endpoint.clone());
                this.choose_overview_host(choice, cx);
            }))
    }

    /// Detailed host card rendered in the Fleet Strip's on-demand popover:
    /// agent counts, CPU/MEM/GPU/VRAM/Disk meters, and listening ports.
    fn host_card(&self, look: &Look, device: &Device, cx: &mut Context<Self>) -> Div {
        let theme = look.theme;
        let sample = device
            .host
            .as_ref()
            .and_then(|host| self.system_load.get(host))
            .and_then(system_load::Reading::latest);
        let cpu = sample.and_then(|sample| sample.cpu);
        let memory = sample.and_then(|sample| sample.memory.map(|memory| memory.percent()));
        let disk = sample.and_then(|sample| sample.disk);
        let gpu = sample
            .and_then(|sample| sample.gpu)
            .filter(|_| self.config.gpu_sampled());
        let agents = match device.link {
            Link::Online => agents_line(device.tally),
            Link::Connecting => fl!("overview-connecting"),
            Link::Offline | Link::Disabled => fl!("overview-not-connected"),
        };
        let ports = self.host_ports(device);
        let card = format!("overview-host-card-{}", device.id);

        div()
            .debug_selector(move || card.clone())
            .occlude()
            .w(px(POPOVER_WIDTH))
            .p_3()
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(look.link(device.link))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(device.label.clone()),
                    )
                    .child(
                        div()
                            .id("overview-host-popover-close")
                            .debug_selector(|| "overview-host-popover-close".into())
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(corners::SMALL))
                            .cursor_pointer()
                            .hover(|style| style.bg(rgb(theme.active)))
                            .child(crate::icons::icon("icons/close.svg", 10., theme.muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.overview.host_popover = None;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(look.small())
                    .text_color(rgb(theme.muted))
                    .child(agents),
            )
            .child(meter(
                look,
                fl!("overview-meter-cpu"),
                None,
                cpu,
                CPU_WARN,
                None,
            ))
            .child(meter(
                look,
                fl!("overview-meter-memory"),
                None,
                memory,
                MEMORY_WARN,
                None,
            ))
            .when_some(gpu, |card, gpu| {
                card.when(gpu.busy.is_some(), |card| {
                    card.child(meter(
                        look,
                        fl!("overview-meter-gpu"),
                        None,
                        gpu.busy,
                        GPU_WARN,
                        None,
                    ))
                })
                .when_some(gpu.memory, |card, memory| {
                    card.child(meter(
                        look,
                        fl!("overview-meter-vram"),
                        None,
                        Some(memory.percent()),
                        VRAM_WARN,
                        None,
                    ))
                })
            })
            .child({
                let selector = format!("overview-host-disk-{}", device.id);
                meter(
                    look,
                    fl!("overview-meter-disk"),
                    disk.map(|disk| {
                        fl!(
                            "system-load-disk-free",
                            free = system_load::storage(disk.available)
                        )
                    }),
                    disk.map(|disk| disk.used_percent()),
                    DISK_WARN,
                    Some(format!("overview-host-disk-{}", device.id)),
                )
                .debug_selector(move || selector.clone())
            })
            .when(!ports.is_empty(), |card| {
                let more = ports.len().saturating_sub(PORTS);
                card.child(
                    div()
                        .pt_1()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(ports.into_iter().take(PORTS).map(|port| {
                            div()
                                .px(px(5.))
                                .rounded(px(corners::SMALL))
                                .border_1()
                                .border_color(rgb(theme.active))
                                .child(look.mono(port))
                        }))
                        .when(more > 0, |ports| ports.child(look.mono(format!("+{more}")))),
                )
            })
    }

    /// `:3000 vite` for each port the host's workspaces listen on, lowest
    /// first, when ports are scanned.
    fn host_ports(&self, device: &Device) -> Vec<String> {
        let Some(endpoint) = self.endpoints.get(device.index) else {
            return Vec::new();
        };
        let live = if device.index == self.selected_endpoint {
            &self.live
        } else {
            &endpoint.live
        };
        let (Some(daemon), Some(snapshot)) = (
            crate::listening_ports::Daemon::of(&endpoint.connection.target),
            live.snapshot.as_deref(),
        ) else {
            return Vec::new();
        };
        let mut ports: Vec<(u16, String)> = snapshot
            .workspaces
            .iter()
            .filter_map(|workspace| self.listening_ports.get(&daemon, &workspace.workspace_id))
            .flat_map(|listed| listed.ports.iter())
            .map(|port| (port.number, port.process.clone()))
            .collect();
        ports.sort();
        ports.dedup();
        ports
            .into_iter()
            .map(|(number, process)| format!(":{number} {process}"))
            .collect()
    }
}

/// An online host's agents, leaving out counts of none as the rest of the
/// Overview does.
pub(super) fn agents_line(tally: Tally) -> String {
    match tally.working {
        0 => fl!("overview-agents", total = tally.total()),
        working => fl!(
            "overview-agents-working",
            total = tally.total(),
            working = working
        ),
    }
}

fn meter(
    look: &Look,
    label: String,
    value: Option<String>,
    percent: Option<f32>,
    warn: f32,
    selector_prefix: Option<String>,
) -> Div {
    let theme = look.theme;
    let fill = percent
        .map(|percent| system_load::severity(percent, warn, theme, theme.ink(theme.palette[2])));
    let text_color = percent.map_or(theme.muted, |percent| {
        system_load::severity(percent, warn, theme, theme.muted)
    });
    let text = match (value, percent) {
        (Some(value), _) => value,
        (None, Some(percent)) => format!("{percent:.0}%"),
        (None, None) => "—".to_owned(),
    };
    let bar_selector = selector_prefix
        .as_ref()
        .map(|prefix| format!("{prefix}-bar"));
    let value_selector = selector_prefix.map(|prefix| format!("{prefix}-value"));
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_none().min_w(px(34.)).child(look.mono(label)))
        .child(
            div()
                .flex_1()
                .min_w(px(METER_MIN))
                .max_w(px(METER))
                .h(px(4.))
                .rounded_full()
                .overflow_hidden()
                .bg(rgb(theme.active))
                .when_some(bar_selector, |bar, selector| {
                    bar.debug_selector(move || selector.clone())
                })
                .when_some(percent.zip(fill), |bar, (percent, fill)| {
                    bar.child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(percent.clamp(0., 100.) / 100.))
                            .bg(rgb(fill)),
                    )
                }),
        )
        .child(
            look.mono(text)
                .min_w_0()
                .truncate()
                .text_color(rgb(text_color))
                .when_some(value_selector, |el, selector| {
                    el.debug_selector(move || selector.clone())
                }),
        )
}
