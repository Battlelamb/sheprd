//! A square per hour or day, coloured by tokens so unpriced models count too.

use crate::card::{HEIGHT, WIDTH, fit_sans, mark};
use crate::habits::share::grouped;
use crate::usage::{
    share::{compact, dollars, period},
    summary::{Bucket, Summary},
};
use std::fmt::Write;

const INK: &str = "#e6edf3";
const MUTED: &str = "#9faebf";
const LEVELS: [&str; 5] = ["#1b2832", "#0a514e", "#078577", "#23bca3", "#65f1c2"];

pub(super) fn draw(summary: &Summary) -> String {
    let mut out = String::with_capacity(12 * 1024);
    let _ = write!(
        out,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="sans-serif"><rect width="{WIDTH}" height="{HEIGHT}" fill="#0d1117"/>"##
    );
    mark(&mut out, (78., 68., 13.), INK, 3.2);
    let _ = write!(
        out,
        r#"<text x="104" y="76" font-size="24" font-weight="700" fill="{INK}">Sheprd</text><text x="196" y="76" font-size="24" fill="{MUTED}">· my {}</text>"#,
        period(summary.range)
    );
    let totals = &summary.totals;
    let (size, tokens) = fit_sans(&compact(totals.processed), 500., 144., 56.);
    let _ = write!(
        out,
        r#"<text x="58" y="276" font-size="{size}" font-weight="800" fill="{}">{tokens}</text>
<text x="64" y="324" font-size="30" fill="{INK}">tokens processed</text>"#,
        LEVELS[4]
    );
    let stats = [
        (dollars(totals.cost.total()), "estimated cost"),
        (
            grouped(totals.sessions),
            if totals.sessions == 1 {
                "session"
            } else {
                "sessions"
            },
        ),
    ];
    for (index, (value, label)) in stats.iter().enumerate() {
        let x = 64 + index * 270;
        let (size, fitted) = fit_sans(value, 244., 52., 24.);
        let _ = write!(
            out,
            r#"<text x="{x}" y="466" font-size="{size}" font-weight="800" fill="{INK}">{fitted}</text><text x="{x}" y="504" font-size="23" fill="{MUTED}">{label}</text>"#
        );
    }
    squares(&mut out, summary);
    let _ = write!(
        out,
        r#"<text x="64" y="636" font-size="18" fill="{MUTED}">Cost estimated at API prices</text><text x="1136" y="636" font-size="20" font-weight="700" fill="{INK}" text-anchor="end">sheprd.org</text></svg>"#
    );
    out
}

fn squares(out: &mut String, summary: &Summary) {
    let counts: Vec<_> = summary
        .series
        .iter()
        .map(|point| {
            point
                .agents
                .iter()
                .fold(0_i64, |sum, agent| sum.saturating_add(agent.tokens.max(0)))
        })
        .collect();
    let Some(&peak) = counts.iter().max() else {
        return;
    };
    // Keep complete 24h, 30d and 90d spans rectangular. Other lengths
    // (including partial summaries) fit in the same area, oldest first.
    let columns = match counts.len() {
        1..=7 => counts.len(),
        24 | 30 => 6,
        90 => 10,
        count => (count as f32 * 1.4).sqrt().ceil() as usize,
    };
    let rows = counts.len().div_ceil(columns);
    let cell = (538. / columns as f32).min(400. / rows as f32);
    let side = cell * 0.86;
    let left = 867. - (columns as f32 * cell - (cell - side)) / 2.;
    let top = 308. - (rows as f32 * cell - (cell - side)) / 2.;
    for (index, &count) in counts.iter().enumerate() {
        let level = if count == 0 {
            0
        } else {
            (count as f64 / peak as f64 * 4.).ceil() as usize
        };
        let _ = write!(
            out,
            r#"<rect x="{:.1}" y="{:.1}" width="{side:.1}" height="{side:.1}" rx="{:.1}" fill="{}"/>"#,
            left + (index % columns) as f32 * cell,
            top + (index / columns) as f32 * cell,
            side * 0.17,
            LEVELS[level],
        );
    }
    let unit = match summary.bucket {
        Bucket::Hour => "hour",
        Bucket::Day => "day",
    };
    let _ = write!(
        out,
        r#"<text x="604" y="554" font-size="20" fill="{MUTED}">Tokens per {unit}</text><text x="910" y="554" font-size="18" fill="{MUTED}" text-anchor="end">Less</text><text x="1130" y="554" font-size="18" fill="{MUTED}" text-anchor="end">More</text>"#
    );
    for (index, color) in LEVELS.iter().enumerate() {
        let _ = write!(
            out,
            r#"<rect x="{}" y="538" width="18" height="18" rx="4" fill="{color}"/>"#,
            922 + index * 25
        );
    }
}
