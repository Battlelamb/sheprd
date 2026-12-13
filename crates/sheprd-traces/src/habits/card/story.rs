//! The story: a portrait card for phone stories, the persona and leverage
//! large over a warm gradient, with snow when the span ends in December.
//! Every string is made here from numbers and fixed words, so nothing
//! needs escaping.

use crate::card::story::{self, LEFT};
use crate::habits::{
    Range, Summary, date,
    share::{grouped, hours, per_day, period, persona},
};
use std::fmt::Write;

pub(super) fn draw(summary: &Summary) -> String {
    let mut out = story::start(december(summary));
    let title = match summary.range {
        Range::Year => format!(
            "WRAPPED · {}",
            date(summary.until, summary.offset)
                .get(..4)
                .unwrap_or_default()
        ),
        range => format!("MY {}", period(range).to_uppercase()),
    };
    let label = persona(summary);
    let size = (1800 / label.chars().count().max(1)).min(120);
    let _ = write!(
        out,
        r#"<text x="{LEFT}" y="330" font-size="32" font-weight="700" letter-spacing="6" fill="white" fill-opacity="0.85">{title}</text><text x="{LEFT}" y="470" font-size="64" fill="white">I was</text><text x="{LEFT}" y="600" font-size="{size}" font-weight="800" fill="white">{label}</text>"#
    );
    let totals = &summary.totals;
    let (value, first, second) = match totals.leverage() {
        Some(leverage) => (
            format!("{leverage:.1}×"),
            format!("my agents worked {} hours", grouped(hours(totals.agent_ms))),
            format!("while I put in {}", grouped(hours(totals.active_ms))),
        ),
        None => (
            grouped(totals.prompts),
            "prompts sent".to_owned(),
            format!("across {} sessions", grouped(totals.sessions)),
        ),
    };
    let _ = write!(
        out,
        r#"<text x="{}" y="900" font-size="280" font-weight="800" fill="white">{value}</text><text x="{LEFT}" y="980" font-size="40" fill="white" fill-opacity="0.9">{first}</text><text x="{LEFT}" y="1032" font-size="40" fill="white" fill-opacity="0.9">{second}</text>"#,
        LEFT - 10.
    );
    let streak = summary.streak.current;
    let mut rows = vec![(grouped(totals.prompts), "prompts sent")];
    if summary.daily.days > 0 {
        rows.push((per_day(summary.daily.active_ms), "a day with Sheprd"));
    }
    rows.push((
        format!("{streak} {}", if streak == 1 { "day" } else { "days" }),
        "current streak",
    ));
    rows.push((grouped(totals.worktrees), "new worktrees"));
    for (index, (value, label)) in rows.iter().enumerate() {
        let y = 1190. + index as f32 * 136.;
        let _ = write!(
            out,
            r#"<text x="{LEFT}" y="{y}" font-size="76" font-weight="800" fill="white">{value}</text><text x="{LEFT}" y="{}" font-size="30" fill="white" fill-opacity="0.8">{label}</text>"#,
            y + 42.
        );
    }
    story::finish(out)
}

/// Whether the span's last day is in December, where it was read.
fn december(summary: &Summary) -> bool {
    date(summary.until, summary.offset).get(5..7) == Some("12")
}
