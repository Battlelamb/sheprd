//! A portrait cost recap with the same frame as the You story.

use super::costs;
use crate::card::{
    escape, fit_sans,
    story::{self, LEFT},
};
use crate::habits::{date, share::grouped};
use crate::usage::{
    share::{compact, dollars, period, persona, short_model},
    summary::{Bucket, Summary},
};
use std::fmt::Write;

const ROOM: f32 = 1080. - 2. * LEFT;

pub(super) fn draw(summary: &Summary) -> String {
    let mut out = story::start(date(summary.until, 0).get(5..7) == Some("12"));
    let totals = &summary.totals;
    let (title_size, title) = fit_sans(persona(summary), ROOM, 120., 52.);
    let (size, cost) = fit_sans(&dollars(totals.cost.total()), ROOM, 260., 88.);
    let _ = write!(
        out,
        r#"<text x="{LEFT}" y="334" font-size="32" font-weight="700" letter-spacing="6" fill="white" fill-opacity="0.85">MY {}</text>
<text x="{LEFT}" y="482" font-size="{title_size}" font-weight="800" fill="white">{title}</text>
<text x="{LEFT}" y="772" font-size="{size}" font-weight="800" fill="white">{cost}</text>
<text x="{LEFT}" y="846" font-size="40" fill="white">Estimated cost at API prices</text>"#,
        period(summary.range).to_uppercase(),
    );
    bars(&mut out, summary);

    let model = summary
        .models
        .first()
        .map_or_else(|| "—".to_owned(), |m| short_model(&m.label));
    let rows = [
        (compact(totals.processed), "tokens processed"),
        (
            grouped(totals.sessions),
            if totals.sessions == 1 {
                "session"
            } else {
                "sessions"
            },
        ),
        (model, "top model"),
    ];
    for (index, (value, label)) in rows.iter().enumerate() {
        let y = 1270 + 154 * index;
        let (size, fitted) = fit_sans(value, ROOM, 82., 48.);
        let _ = write!(
            out,
            r#"<text x="{LEFT}" y="{y}" font-size="{size}" font-weight="800" fill="white">{}</text><text x="{LEFT}" y="{}" font-size="32" fill="white" fill-opacity="0.85">{label}</text>"#,
            escape(&fitted),
            y + 46
        );
    }
    story::finish(out)
}

fn bars(out: &mut String, summary: &Summary) {
    let series = costs(summary);
    let peak = series.iter().copied().fold(0., f64::max);
    if peak <= 0. {
        return;
    }
    let step = ROOM / series.len() as f32;
    for (index, cost) in series.iter().enumerate() {
        let height = (cost / peak) as f32 * 180.;
        let _ = write!(
            out,
            r#"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{height:.1}" rx="3" fill="white" fill-opacity="0.85"/>"#,
            LEFT + index as f32 * step,
            1100. - height,
            step * 0.76,
        );
    }
    let unit = match summary.bucket {
        Bucket::Hour => "hour",
        Bucket::Day => "day",
    };
    let _ = write!(
        out,
        r#"<text x="{LEFT}" y="1146" font-size="30" fill="white" fill-opacity="0.85">Cost per {unit}</text>"#
    );
}
