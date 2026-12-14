//! The square feed card and the vertical replay use the same cumulative
//! curves. The mobile encoder requests one frame at a time and holds the
//! final card for the second half of the six-second clip.
use super::{Error, Summary};
use std::fmt::Write;

pub const LAST_FRAME: u8 = 48;
const CREAM: &str = "#fff3e0";
const ORANGE: &str = "#ff8447";

pub fn square(summary: &Summary) -> Result<Vec<u8>, Error> {
    render(summary, (1080, 1080), LAST_FRAME)
}

pub fn replay(summary: &Summary, frame: u8, thumbnail: bool) -> Result<Vec<u8>, Error> {
    let size = if thumbnail { (144, 256) } else { (720, 1280) };
    render(summary, size, frame.min(LAST_FRAME))
}

fn render(summary: &Summary, size: (u32, u32), frame: u8) -> Result<Vec<u8>, Error> {
    crate::card::mobile_png(&draw(summary, size, frame), size)
}

fn duration(ms: f64) -> String {
    let hours = ms / 3_600_000.;
    if hours == 0. {
        "0h".into()
    } else if hours < 1. / 60. {
        "&lt;1m".into()
    } else if hours < 1. {
        format!("{:.0}m", hours * 60.)
    } else if hours < 10. && hours.fract() > 0.05 {
        format!("{hours:.1}h")
    } else if hours < 100_000. {
        format!("{hours:.0}h")
    } else {
        "99k+h".into()
    }
}

struct Chart {
    width: f64,
    top: f64,
    bottom: f64,
    progress: f64,
    max_ms: f64,
}

impl Chart {
    /// Use the shape of the recorded days and anchor the endpoint to the
    /// displayed total (combined summaries can round individual days).
    fn curve(&self, out: &mut String, summary: &Summary, agents: bool) {
        let (color, label, total) = if agents {
            (ORANGE, "Agents", summary.totals.agent_ms)
        } else {
            (CREAM, "Me", summary.totals.active_ms)
        };
        let total = total.max(0) as f64;
        let readings = summary
            .days
            .iter()
            .map(|day| (if agents { day.agent_ms } else { day.active_ms }).max(0) as f64);
        let sum: f64 = readings.clone().sum();
        let mut path = format!("M48 {}", self.bottom);
        let mut value = 0.;
        let mut x = 48.;
        let mut y = self.bottom;
        let span = self.width - 96.;
        let count = summary.days.len() as f64;
        if sum > 0. {
            for (i, ms) in readings.enumerate() {
                let fraction = (self.progress * count - i as f64).clamp(0., 1.);
                if fraction == 0. {
                    break;
                }
                value += fraction * ms * total / sum;
                x = 48. + span * (i as f64 + fraction) / count;
                y = self.bottom - (self.bottom - self.top) * value / self.max_ms;
                let _ = write!(path, " L{x:.2} {y:.2}");
            }
        } else {
            // No day series on an older summary. Only show its final total.
            value = total;
        }
        if agents && sum > 0. {
            let _ = write!(
                out,
                r#"<path d="{path} V{} H48 Z" fill="url(#area)"/>"#,
                self.bottom
            );
        }
        if sum > 0. {
            let _ = write!(
                out,
                r#"<path d="{path}" fill="none" stroke="{color}" stroke-width="5" stroke-linejoin="round" stroke-linecap="round"/><circle cx="{x}" cy="{y}" r="14" fill="{color}" opacity=".26"/><circle cx="{x}" cy="{y}" r="7" fill="{color}"/>"#
            );
        }
        let left = if agents { self.width - 229. } else { 49. };
        let end = if agents { self.width - 48. } else { 181. };
        let _ = write!(
            out,
            r##"<circle cx="{left}" cy="{}" r="6" fill="{color}"/><text x="{}" y="{}" fill="#b7afb0" font-size="17">{label}</text><text x="{end}" y="{}" font-size="25" text-anchor="end" fill="{color}">{}</text>"##,
            self.bottom + 42.,
            left + 15.,
            self.bottom + 49.,
            self.bottom + 50.,
            duration(value)
        );
    }
}

fn draw(summary: &Summary, pixels: (u32, u32), frame: u8) -> String {
    let square = pixels.0 == pixels.1;
    let (w, h, header, top, bottom) = if square {
        (800., 800, 46, 238., 442.)
    } else {
        (540., 960, 90, 268., 524.)
    };
    let center = w / 2.;
    let progress = 1. - (1. - f64::from(frame) / f64::from(LAST_FRAME)).powf(1.25);
    let days = summary.range.days();
    let mut out = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="0 0 {w} {h}" font-family="sans-serif" font-weight="700" fill="{CREAM}">
    <defs>
    <radialGradient id="flare" cx=".9" cy="0" r=".7"><stop stop-color="#492418"/><stop offset="1" stop-color="#151416"/></radialGradient>
    <linearGradient id="area" x2="0" y2="1"><stop stop-color="#ff7839" stop-opacity=".32"/><stop offset="1" stop-color="#ff7839" stop-opacity="0"/></linearGradient>
    </defs>
    <rect width="{w}" height="{h}" fill="url(#flare)"/>
    <g transform="translate(38 {header})">
    <g transform="scale(.45)"><rect width="100" height="100" rx="26" fill="#ee712d"/>
    <path d="M50 50 C60 50 70 60 72 68 C74 76 68 80 61 79 C56 78 54 76 50 76 C46 76 44 78 39 79 C32 80 26 76 28 68 C30 60 40 50 50 50Z"/>
    <ellipse cx="27" cy="45" rx="7" ry="9" transform="rotate(-25 27 45)"/>
    <ellipse cx="41" cy="31" rx="7" ry="10" transform="rotate(-8 41 31)"/>
    <ellipse cx="59" cy="31" rx="7" ry="10" transform="rotate(8 59 31)"/>
    <ellipse cx="73" cy="45" rx="7" ry="9" transform="rotate(25 73 45)"/></g>
    <text x="56" y="33" font-size="30" letter-spacing="-1">Sheprd</text>
    <text x="{}" y="27" font-size="15" text-anchor="end" font-family="monospace" letter-spacing="1.5">LAST {days} DAYS</text>
    <path stroke="#554038" d="M0 70 H{}"/></g>
    <text x="{center}" y="{}" text-anchor="middle" font-size="{}" letter-spacing="-1">Me vs. my agents</text>
    <g fill="#524743" opacity=".85">"##,
        pixels.0,
        pixels.1,
        w - 76.,
        w - 76.,
        top - 45.,
        if square { 58 } else { 46 }
    );
    for i in 0..=30 {
        for j in 0..=10 {
            let _ = write!(
                out,
                r#"<circle cx="{}" cy="{}" r="1.2"/>"#,
                48. + (w - 96.) * f64::from(i) / 30.,
                bottom - (bottom - top) * f64::from(j) / 10.
            );
        }
    }
    out.push_str("</g>");
    let chart = Chart {
        width: w,
        top,
        bottom,
        progress,
        max_ms: summary.totals.active_ms.max(summary.totals.agent_ms).max(1) as f64,
    };
    chart.curve(&mut out, summary, true);
    chart.curve(&mut out, summary, false);
    let base = bottom + 220.;
    let (label, value, question) = match summary.totals.leverage() {
        Some(ratio) => {
            let ratio = if ratio < 0.05 {
                "&lt;0.1×".into()
            } else if ratio >= 10_000. {
                "10k+×".into()
            } else {
                format!("{ratio:.1}×")
            };
            (
                "AGENT HOURS / MY ACTIVE HOURS",
                ratio,
                "What’s your multiplier?",
            )
        }
        None => (
            "PROMPTS",
            super::super::share::grouped(summary.totals.prompts),
            "How many did you send?",
        ),
    };
    let (value, size) = if frame == LAST_FRAME {
        let size = (590 / value.chars().count().max(1)).min(135);
        (value, size)
    } else {
        (
            format!("DAY {}", (progress * days as f64).ceil().max(1.)),
            75,
        )
    };
    let _ = write!(
        out,
        r##"<g text-anchor="middle"><text x="{center}" y="{}" font-size="15" font-family="monospace" fill="#b7afb0" letter-spacing="1.2">{label}</text>
    <text x="{center}" y="{base}" font-size="{size}" fill="{ORANGE}" letter-spacing="-2">{value}</text>
    <text x="{center}" y="{}" font-size="{}" letter-spacing="-1">{question}</text>
    <text x="{center}" y="{}" font-family="monospace" font-size="21" fill="{ORANGE}">sheprd.org</text></g></svg>"##,
        base - 116.,
        base + 58.,
        if square { 40 } else { 32 },
        base + 103.
    );
    out
}

#[cfg(test)]
mod tests;
