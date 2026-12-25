//! Drawing a host's load: a CPU sparkline and a memory meter with their
//! shares in the status bar and on roomy host rows, a GPU sparkline and a
//! video memory meter on a line of their own, two small gauges after a
//! compact host's name, and the details in a tooltip.

mod cpu;

use super::{HISTORY, Reading, sample::Memory};
use crate::{
    config::{Theme, status_bar::Detail},
    i18n::fl,
    usage::Host,
    window::SheprdWindow,
};
use cpu::CpuRatio;
use gpui::{prelude::*, *};

const BAR_WIDTH: f32 = 2.;
const BAR_GAP: f32 = 1.;
const GRAPH_HEIGHT: f32 = 11.;
const METER_WIDTH: f32 = 32.;
const GAUGE_WIDTH: f32 = 3.;
const ITEM_GAP: f32 = 5.;
const COLUMN_GAP: f32 = 10.;
/// Glyphs a share takes at most: `100%`.
const SHARE_GLYPHS: f32 = 4.;
pub(crate) const CPU_WARN: f32 = 75.;
pub(crate) const MEMORY_WARN: f32 = 80.;
pub(crate) const GPU_WARN: f32 = 75.;
pub(crate) const VRAM_WARN: f32 = 80.;
/// A home volume this full is worth a look.
pub(crate) const DISK_WARN: f32 = 80.;
const CRITICAL: f32 = 90.;

impl SheprdWindow {
    /// The selected host's load; nothing while hidden or before the host's
    /// first answer.
    pub(crate) fn render_system_load(&self) -> Option<impl IntoElement> {
        if !self.config.show_system_load {
            return None;
        }
        let host = self.selected_host()?;
        let reading = self.system_load.get(&host)?;
        let theme = &self.theme;
        let segment = div()
            .id("system-load")
            .debug_selector(|| "system-load".into())
            // The tooltip's text, which a screen reader cannot hover for.
            .role(Role::Label)
            .aria_value(details(reading, &host))
            .flex()
            .flex_none()
            .items_center()
            .px(px(6.))
            .h_full()
            .tooltip(tooltip(reading, &host, theme));
        if reading.latest().is_none() {
            // A host that never answered says so; one still starting shows nothing.
            reading.error()?;
            return Some(
                segment.child(
                    div()
                        .text_color(rgb(theme.muted))
                        .child(fl!("system-load-unavailable")),
                ),
            );
        }
        Some(segment.child(line(
            reading,
            theme,
            None,
            self.config.status_bar.system_load,
        )))
    }

    /// The selected host's GPU, when `show_gpu_load` is on and the host has
    /// a card that reports its usage.
    pub(crate) fn render_gpu_load(&self) -> Option<impl IntoElement> {
        if !self.config.show_gpu_load {
            return None;
        }
        let host = self.selected_host()?;
        let reading = self.system_load.get(&host)?;
        let theme = &self.theme;
        let line = gpu_line(reading, theme, None, self.config.status_bar.gpu_detail)?;
        Some(
            div()
                .id("gpu-load")
                .debug_selector(|| "gpu-load".into())
                .role(Role::Label)
                .aria_value(details(reading, &host))
                .flex()
                .flex_none()
                .items_center()
                .px(px(6.))
                .h_full()
                .tooltip(tooltip(reading, &host, theme))
                .child(line),
        )
    }

    /// The selected host's home disk space, when `show_disk_space` is on and
    /// the host reports its volume.
    pub(crate) fn render_disk_space(&self) -> Option<impl IntoElement> {
        if !self.config.show_disk_space {
            return None;
        }
        let host = self.selected_host()?;
        let reading = self.system_load.get(&host)?;
        let theme = &self.theme;
        let line = disk_line(reading, theme, None, self.config.status_bar.disk_detail)?;
        Some(
            div()
                .id("disk-space")
                .debug_selector(|| "disk-space".into())
                .role(Role::Label)
                .aria_value(details(reading, &host))
                .flex()
                .flex_none()
                .items_center()
                .px(px(6.))
                .h_full()
                .tooltip(tooltip(reading, &host, theme))
                .child(line),
        )
    }
}

/// A tooltip naming the host, its cores, load, memory in gigabytes, and GPU.
pub(crate) fn tooltip(
    reading: &Reading,
    host: &Host,
    theme: &Theme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = SharedString::from(details(reading, host));
    let (foreground, surface) = (theme.foreground, theme.surface);
    move |_, cx| {
        cx.new(|_| crate::usage::Hint {
            text: text.clone(),
            foreground,
            surface,
        })
        .into()
    }
}

/// Shared widths for the host's CPU and GPU lines. Keep memory and VRAM
/// aligned, giving the numbers priority over graphs on narrow sidebars.
#[derive(Clone, Copy)]
pub(crate) struct SidebarColumns {
    glyph: f32,
    processor_label: f32,
    memory_label: f32,
    ratio: Option<CpuRatio>,
    history: bool,
    meter: bool,
}

impl SidebarColumns {
    pub(crate) fn new(load: Option<&Reading>, glyph: f32, width: f32) -> Self {
        let sample = load.and_then(Reading::latest);
        // RTL host rows align at the right edge. A wider translated VRAM
        // label would shift the entire GPU line unless both reserve its width.
        let (processor, memory) = if sample.is_some_and(|s| s.gpu.is_some()) {
            let longest = |a: String, b: String| a.chars().count().max(b.chars().count()) as f32;
            (
                longest(fl!("system-load-cpu"), fl!("system-load-gpu")),
                longest(fl!("system-load-memory"), fl!("system-load-video-memory")),
            )
        } else {
            (3., 4.)
        };
        let room =
            width - (processor + memory + 2. * SHARE_GLYPHS) * glyph - 2. * ITEM_GAP - COLUMN_GAP;
        let ratio = sample.and_then(|s| CpuRatio::fitting(s.cpu, s.cores, glyph, room));
        let remaining = room - ratio.map_or(0., |ratio| ratio.width);
        let spark = HISTORY as f32 * (BAR_WIDTH + BAR_GAP) - BAR_GAP + ITEM_GAP;
        Self {
            glyph,
            processor_label: processor * glyph,
            memory_label: memory * glyph,
            ratio,
            history: remaining >= spark,
            meter: remaining >= spark + METER_WIDTH + ITEM_GAP,
        }
    }
}

fn cpu_ratio(ratio: CpuRatio, theme: &Theme) -> Div {
    div()
        .debug_selector(|| "system-load-cpu-ratio".into())
        .flex_none()
        .w(px(ratio.width))
        .whitespace_nowrap()
        .text_color(rgb(theme.muted))
        .child(ratio.label())
}

/// The sidebar adds the rounded CPU count. The status bar sizes itself
/// to the percentages alone.
pub(crate) fn line(
    reading: &Reading,
    theme: &Theme,
    sidebar: Option<SidebarColumns>,
    detail: Detail,
) -> Div {
    let glyph = sidebar.map(|columns| columns.glyph);
    let graphs = detail == Detail::Detailed;
    let Some(sample) = reading.latest() else {
        return div()
            .text_color(rgb(theme.muted))
            .child(fl!("system-load-waiting"));
    };
    // The numbers are the last good ones while a refresh fails.
    let stale = reading.error().is_some();
    let label = |name: String| div().flex_none().text_color(rgb(theme.muted)).child(name);
    let mut cpu = div()
        .debug_selector(|| "system-load-cpu".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ITEM_GAP))
        .child(
            label(fl!("system-load-cpu"))
                .when_some(sidebar, |label, columns| {
                    label.min_w(px(columns.processor_label))
                })
                .debug_selector(|| "system-load-cpu-label".into()),
        )
        .when(graphs && sidebar.is_none_or(|c| c.history), |cpu| {
            cpu.child(sparkline(reading.history(), CPU_WARN, theme))
        });
    if let Some(value) = sample.cpu {
        let percent = share(value, CPU_WARN, stale, theme, glyph);
        cpu = cpu.child(if let Some(ratio) = sidebar.and_then(|c| c.ratio) {
            div()
                .flex()
                .flex_none()
                .child(percent)
                .child(cpu_ratio(ratio, theme))
        } else {
            percent
        });
    }
    let memory = sample.memory.map(|memory| {
        div()
            .debug_selector(|| "system-load-memory".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ITEM_GAP))
            .child(label(fl!("system-load-memory")).when_some(
                sidebar.filter(|_| sample.gpu.is_some()),
                |label, columns| label.min_w(px(columns.memory_label)),
            ))
            .when(graphs && sidebar.is_none_or(|c| c.meter), |row| {
                row.child(meter(memory, MEMORY_WARN, theme))
            })
            .child(share(memory.percent(), MEMORY_WARN, stale, theme, glyph))
    });
    div()
        .flex()
        .items_center()
        .gap(px(COLUMN_GAP))
        .overflow_hidden()
        .child(cpu)
        .children(memory)
}

/// `GPU ▁▃▂▅ 45%  VRAM ━━─ 38%`, laid out as [`line`] lays out CPU and
/// memory so the two lines' columns align; None on a host without a GPU.
pub(crate) fn gpu_line(
    reading: &Reading,
    theme: &Theme,
    sidebar: Option<SidebarColumns>,
    detail: Detail,
) -> Option<Div> {
    let glyph = sidebar.map(|columns| columns.glyph);
    let gpu = reading.latest()?.gpu?;
    let graphs = detail == Detail::Detailed;
    let stale = reading.error().is_some();
    let label = |name: String| div().flex_none().text_color(rgb(theme.muted)).child(name);
    let column = |busy: f32| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ITEM_GAP))
            .child(
                label(fl!("system-load-gpu"))
                    .when_some(sidebar, |label, columns| {
                        label.min_w(px(columns.processor_label))
                    })
                    .debug_selector(|| "system-load-gpu-label".into()),
            )
            .when(graphs && sidebar.is_none_or(|c| c.history), |row| {
                row.child(sparkline(reading.gpu_history(), GPU_WARN, theme))
            })
            .child(share(busy, GPU_WARN, stale, theme, glyph))
            .when_some(sidebar.and_then(|c| c.ratio), |row, ratio| {
                // Both numeric rows run left to right even in RTL chrome.
                // The CPU count always follows the percentage on its right.
                row.pr(px(ratio.width))
            })
    };
    let busy = match gpu.busy {
        Some(busy) => Some(column(busy).debug_selector(|| "system-load-gpu".into())),
        // A card that reports memory but not utilization (`[N/A]`) keeps
        // the column's room on aligned rows, so VRAM stays under memory.
        None => glyph
            .filter(|_| gpu.memory.is_some())
            .map(|_| column(0.).invisible()),
    };
    let memory = gpu.memory.map(|memory| {
        div()
            .debug_selector(|| "system-load-vram".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(ITEM_GAP))
            .child(
                label(fl!("system-load-video-memory")).when_some(sidebar, |label, columns| {
                    label.min_w(px(columns.memory_label))
                }),
            )
            .when(graphs && sidebar.is_none_or(|c| c.meter), |row| {
                row.child(meter(memory, VRAM_WARN, theme))
            })
            .child(share(memory.percent(), VRAM_WARN, stale, theme, glyph))
    });
    if busy.is_none() && memory.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(COLUMN_GAP))
            .overflow_hidden()
            .children(busy)
            .children(memory),
    )
}

/// `DISK ━━─ 82%  42 GB free`, or `DISK 82%  42 GB free` when compact; None
/// before a host reports its home volume.
pub(crate) fn disk_line(
    reading: &Reading,
    theme: &Theme,
    glyph: Option<f32>,
    detail: Detail,
) -> Option<Div> {
    let disk = reading.latest()?.disk?;
    let used = disk.used_percent();
    let graphs = detail == Detail::Detailed;
    let stale = reading.error().is_some();
    let label = |name: String| div().flex_none().text_color(rgb(theme.muted)).child(name);
    let free = fl!("system-load-disk-free", free = storage(disk.available));
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .overflow_hidden()
            .child(
                div()
                    .debug_selector(|| "system-load-disk".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(ITEM_GAP))
                    .child(label(fl!("system-load-disk")))
                    .when(graphs, |row| {
                        row.child(percent_meter(used, DISK_WARN, theme))
                    })
                    .child(share(used, DISK_WARN, stale, theme, glyph)),
            )
            .child(
                div()
                    .debug_selector(|| "system-load-disk-free".into())
                    .flex_none()
                    .text_color(rgb(if stale {
                        theme.muted
                    } else {
                        severity(used, DISK_WARN, theme, theme.muted)
                    }))
                    .child(free),
            ),
    )
}

/// Vertical gauges with their shares, for a host row with no room for a
/// second line, and the width they take. Include the CPU count only when
/// the room left after all enabled gauges can hold it at full load.
pub(crate) fn gauges(
    reading: &Reading,
    theme: &Theme,
    glyph: f32,
    height: f32,
    available: f32,
    config: &crate::config::Config,
) -> (f32, Div) {
    let load = config.show_system_load;
    let item_width = GAUGE_WIDTH + 2. + glyph * SHARE_GLYPHS;
    let sample = reading.latest();
    let busy = sample
        .and_then(|sample| sample.gpu)
        .and_then(|card| card.busy)
        .filter(|_| config.show_sidebar_gpu_load);
    let disk_used = sample
        .and_then(|sample| sample.disk)
        .filter(|_| config.show_sidebar_disk_space)
        .map(|disk| disk.used_percent());
    let items = if load { 2. } else { 0. }
        + if busy.is_some() { 1. } else { 0. }
        + if disk_used.is_some() { 1. } else { 0. };
    let width = (items * item_width + (items - 1.).max(0.) * ITEM_GAP).max(0.);
    let Some(sample) = sample else {
        return (width, div().w(px(width)).flex_none());
    };
    let ratio = CpuRatio::fitting(
        sample.cpu.filter(|_| load),
        sample.cores,
        glyph,
        available - width,
    );
    let width = width + ratio.map_or(0., |ratio| ratio.width);
    let stale = reading.error().is_some();
    let item = |value: f32, warn: f32| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .child(gauge(value, warn, height, theme))
            .child(share(value, warn, stale, theme, Some(glyph)))
    };
    let mut row = div()
        .debug_selector(|| "system-load-gauges".into())
        .w(px(width))
        .flex()
        .flex_none()
        .justify_end()
        .items_center()
        .gap(px(ITEM_GAP));
    if let Some(cpu) = sample.cpu.filter(|_| load) {
        row = row.child(
            div()
                .flex()
                .flex_none()
                .child(item(cpu, CPU_WARN))
                .when_some(ratio, |row, ratio| row.child(cpu_ratio(ratio, theme))),
        );
    }
    if let Some(memory) = sample.memory.filter(|_| load) {
        row = row.child(item(memory.percent(), MEMORY_WARN));
    }
    if let Some(busy) = busy {
        row = row.child(item(busy, GPU_WARN).debug_selector(|| "system-load-gpu-gauge".into()));
    }
    if let Some(used) = disk_used {
        row = row.child(item(used, DISK_WARN).debug_selector(|| "system-load-disk-gauge".into()));
    }
    (width, row)
}

fn share(value: f32, warn: f32, stale: bool, theme: &Theme, glyph: Option<f32>) -> Div {
    div()
        .flex_none()
        .when_some(glyph, |text, glyph| {
            text.w(px(glyph * SHARE_GLYPHS)).flex().justify_end()
        })
        .when(glyph.is_none(), |text| text.min_w(px(28.)))
        .text_color(rgb(if stale {
            theme.muted
        } else {
            severity(value, warn, theme, theme.foreground)
        }))
        .child(format!("{value:.0}%"))
}

/// `normal` below `warn`, yellow from it, red once critical.
pub(crate) fn severity(value: f32, warn: f32, theme: &Theme, normal: u32) -> u32 {
    if value >= CRITICAL {
        theme.ink(theme.palette[1])
    } else if value >= warn {
        theme.ink(theme.palette[3])
    } else {
        normal
    }
}

/// Oldest on the left; empty slots wait on the left until history fills.
fn sparkline(history: impl ExactSizeIterator<Item = f32>, warn: f32, theme: &Theme) -> Div {
    let empty = HISTORY.saturating_sub(history.len());
    let bars = std::iter::repeat_n(None, empty)
        .chain(history.map(Some))
        .map(|value| {
            let bar = div().w(px(BAR_WIDTH)).flex_none().rounded(px(0.5));
            match value {
                Some(value) => bar
                    .h(px((GRAPH_HEIGHT * value / 100.).max(1.)))
                    .bg(rgb(severity(value, warn, theme, theme.muted))),
                None => bar.h(px(1.)).bg(rgb(theme.active)),
            }
        });
    div()
        .flex()
        .flex_none()
        .items_end()
        .gap(px(BAR_GAP))
        .h(px(GRAPH_HEIGHT))
        .children(bars)
}

fn meter(memory: Memory, warn: f32, theme: &Theme) -> Div {
    percent_meter(memory.percent(), warn, theme)
}

fn percent_meter(used: f32, warn: f32, theme: &Theme) -> Div {
    div()
        .w(px(METER_WIDTH))
        .h(px(5.))
        .flex_none()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(theme.active))
        .child(
            div()
                .h_full()
                .w(px(METER_WIDTH * used.clamp(0., 100.) / 100.))
                .rounded_full()
                .bg(rgb(severity(used, warn, theme, theme.muted))),
        )
}

/// A meter standing up, filling from the bottom.
fn gauge(value: f32, warn: f32, height: f32, theme: &Theme) -> Div {
    div()
        .w(px(GAUGE_WIDTH))
        .h(px(height))
        .flex()
        .flex_col()
        .justify_end()
        .flex_none()
        .rounded(px(1.))
        .overflow_hidden()
        .bg(rgb(theme.active))
        .child(
            div()
                .w_full()
                .h(px((height * value / 100.).max(1.)))
                .bg(rgb(severity(value, warn, theme, theme.muted))),
        )
}

pub(super) fn details(reading: &Reading, host: &Host) -> String {
    let mut lines = vec![match host {
        Host::Local => fl!("system-load-this-machine"),
        Host::Demo => fl!("system-load-demo"),
        Host::Ssh(target) => target.clone(),
        Host::Wsl(distro) => fl!("system-load-wsl", distro = distro.as_str()),
        #[cfg(feature = "azure")]
        Host::Azure { id, .. } => match crate::azure::machine::Machine::parse(id) {
            crate::azure::machine::Machine::Vm(name) => {
                fl!("system-load-azure-vm", name = name.to_string())
            }
            crate::azure::machine::Machine::Sandbox(_) => fl!("system-load-azure-sandbox"),
        },
    }];
    if let Some(sample) = reading.latest() {
        let percent = |value: f32| format!("{value:.0}");
        let cores = sample.cores.unwrap_or_default();
        let mut cpu = match sample.cpu {
            Some(value) => fl!(
                "system-load-tooltip-cpu",
                percent = percent(value),
                cores = cores
            ),
            None => fl!("system-load-tooltip-cpu-measuring", cores = cores),
        };
        if let Some([one, five, fifteen]) = sample.load {
            let load = fl!(
                "system-load-tooltip-load",
                one = format!("{one:.2}"),
                five = format!("{five:.2}"),
                fifteen = format!("{fifteen:.2}")
            );
            cpu = fl!("system-load-tooltip-joined", first = cpu, second = load);
        }
        lines.push(cpu);
        if let Some(memory) = sample.memory {
            lines.push(fl!(
                "system-load-tooltip-memory",
                used = gigabytes(memory.used),
                total = gigabytes(memory.total),
                percent = percent(memory.percent())
            ));
        }
        if let Some(gpu) = sample.gpu {
            lines.push(match gpu.busy {
                Some(busy) => fl!(
                    "system-load-tooltip-gpu",
                    percent = percent(busy),
                    cards = gpu.count
                ),
                None => fl!("system-load-tooltip-gpu-unmeasured", cards = gpu.count),
            });
            if let Some(memory) = gpu.memory {
                lines.push(fl!(
                    "system-load-tooltip-video-memory",
                    used = gigabytes(memory.used),
                    total = gigabytes(memory.total),
                    percent = percent(memory.percent())
                ));
            }
        }
        if let Some(disk) = sample.disk {
            lines.push(fl!(
                "system-load-tooltip-disk",
                free = storage(disk.available),
                total = storage(disk.total),
                percent = percent(disk.used_percent())
            ));
        }
        if let Some(seconds) = sample.uptime {
            lines.push(fl!("system-load-tooltip-up", uptime = uptime(seconds)));
        }
    }
    if let Some(error) = reading.error() {
        lines.push(error.to_owned());
    }
    lines.join("\n")
}

/// A volume's size in binary units, as short as a table column wants:
/// `6.8 GB`, `381 GB`, `1.2 TB`.
pub(crate) fn storage(bytes: u64) -> String {
    let gigabytes = bytes as f64 / f64::from(1u32 << 30);
    if gigabytes >= 1024. {
        fl!(
            "system-load-terabytes",
            size = format!("{:.1}", gigabytes / 1024.)
        )
    } else if gigabytes >= 10. {
        fl!("system-load-gigabytes", size = format!("{gigabytes:.0}"))
    } else {
        fl!("system-load-gigabytes", size = format!("{gigabytes:.1}"))
    }
}

/// How long a host has been up, in its two largest units: `116d 0h`,
/// `3h 12m`, `12m`.
pub(crate) fn uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    if days > 0 {
        fl!("system-load-uptime-days", days = days, hours = hours)
    } else if hours > 0 {
        fl!("system-load-uptime-hours", hours = hours, minutes = minutes)
    } else {
        fl!("system-load-uptime-minutes", minutes = minutes)
    }
}

/// Binary gigabytes, as Activity Monitor and `free -h` count them.
pub(super) fn gigabytes(bytes: u64) -> String {
    fl!(
        "system-load-gigabytes",
        size = format!("{:.1}", bytes as f64 / f64::from(1u32 << 30))
    )
}
