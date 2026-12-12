//! The You page laid out: the span picker for the header, then the
//! headline tiles, the hours per day beside the hours you prompt, the
//! year of days, your prompts and what the app counted, and the shares.

use super::{app_now, parts};
use crate::{
    SheprdWindow,
    devices_overview::Look,
    i18n::fl,
    usage::{
        activity::{
            format,
            parts::{Metric, Paint, tile},
        },
        machines,
    },
};
use gpui::{prelude::*, *};
use sheprd_traces::habits::{Range, Share, Summary, counts::Day};

impl SheprdWindow {
    /// The span picker, for the section's header.
    pub(crate) fn usage_you_controls(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let span = self.machines.view.you_span;
        let ranges = Range::ALL.map(|range| {
            let label = match range {
                Range::Week => fl!("usage-machines-range-week"),
                Range::Month => fl!("usage-machines-range-month"),
                Range::Quarter => fl!("usage-machines-range-quarter"),
                Range::Year => fl!("usage-you-range-year"),
            };
            let selector = format!("usage-you-range-{}", range.as_str());
            machines::segment(look, selector, label, range == span).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.set_usage_you_span(range, cx)),
            )
        });
        div()
            .flex()
            .items_center()
            .gap_3()
            .when(self.usage_you.updating(), |row| {
                row.child(
                    div()
                        .debug_selector(|| "usage-you-updating".into())
                        .text_size(look.small())
                        .text_color(rgb(look.theme.subtext()))
                        .child(fl!("usage-you-updating")),
                )
            })
            .child(machines::switch(look).children(ranges))
    }

    /// The page's body below the header.
    pub(crate) fn usage_you_body(&self, cx: &mut Context<Self>) -> Div {
        let paint = Paint {
            theme: &self.theme,
            size: self.config.ui.size,
            metric: Metric::Tokens,
        };
        let you = &self.usage_you;
        let mut body = div()
            .debug_selector(|| "usage-you".into())
            .flex()
            .flex_col()
            .gap_3();
        if let Some(error) = &you.error {
            body = body.child(
                div()
                    .text_color(rgb(self.theme.ink(self.theme.palette[1])))
                    .child(fl!("usage-you-error", error = error.clone())),
            );
        }
        let Some(summary) = you.summary.clone() else {
            return body.child(paint.label(fl!("usage-you-loading")));
        };
        if summary.totals.prompts == 0 {
            body = body.child(
                paint
                    .card()
                    .debug_selector(|| "usage-you-empty".into())
                    .child(paint.label(fl!("usage-you-empty"))),
            );
        }
        let hover = cx.entity().downgrade();
        let on_hover = move |day: Option<usize>, _: &mut Window, cx: &mut App| {
            let _ = hover.update(cx, |this, cx| this.hover_usage_you_day(day, cx));
        };
        let long = matches!(summary.range, Range::Quarter | Range::Year);
        let note = match summary.history_since {
            Some(since) => fl!("usage-you-note", day = parts::day(since, summary.offset)),
            None => fl!("usage-you-note-empty"),
        };
        body.child(headline(&paint, &summary))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(parts::hours_chart(&paint, &summary, you.hovered, on_hover))
                    .child(parts::hours_of_day(&paint, &summary)),
            )
            .when(long, |body| body.child(parts::every_day(&paint, &summary)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(column(
                        paint.heading(fl!("usage-you-prompting")),
                        prompting(&paint, &summary),
                    ))
                    .child(column(
                        paint.heading(fl!("usage-you-hands")),
                        hands(&paint, &summary, &you.seen),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(column(
                        paint.heading(fl!("usage-you-devices")),
                        parts::rows(&paint, "usage-you-devices", self.devices(&summary)),
                    ))
                    .child(column(
                        paint.heading(fl!("usage-you-agents-share")),
                        parts::rows(
                            &paint,
                            "usage-you-agents-share",
                            shares(&summary.agents, |share| {
                                (
                                    format::agent(&share.label),
                                    format::agent_color(&self.theme, &share.label),
                                )
                            }),
                        ),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(column(
                        paint.heading(fl!("usage-you-models")),
                        parts::rows(
                            &paint,
                            "usage-you-models",
                            shares(&summary.models, |share| {
                                (share.label.clone(), self.theme.subtext())
                            }),
                        ),
                    ))
                    .child(column(
                        paint.heading(fl!("usage-you-projects")),
                        parts::rows(&paint, "usage-you-projects", projects(&paint, &summary)),
                    )),
            )
            .child(column(
                paint.heading(fl!("usage-you-commands")),
                commands(&paint, &summary),
            ))
            .child(paint.label(note))
    }

    fn devices(&self, summary: &Summary) -> Vec<(String, f64, String, u32)> {
        let theme = &self.theme;
        shares(&summary.devices, |share| match share.label.as_str() {
            "desktop" => (fl!("usage-you-device-desktop"), theme.ink(theme.palette[4])),
            "phone_app" => (fl!("usage-you-device-phone"), theme.ink(theme.palette[2])),
            "terminal" => (
                fl!("usage-you-device-terminal"),
                theme.ink(theme.palette[3]),
            ),
            "other" => (fl!("usage-you-device-other"), theme.subtext()),
            // A device a newer Sheprd names, as its note wrote it.
            device => (device.to_owned(), theme.subtext()),
        })
    }
}

/// Leverage, your hours, agent hours, prompts, new worktrees, and the
/// streak, each with its change from the span before.
fn headline(paint: &Paint, summary: &Summary) -> Div {
    let (now, before) = (&summary.totals, &summary.previous);
    let range = summary.range.as_str();
    let leverage = now.leverage().map_or_else(
        || fl!("usage-you-leverage-none"),
        |value| fl!("usage-you-leverage-value", value = format!("{value:.1}")),
    );
    paint
        .card()
        .debug_selector(|| "usage-you-headline".into())
        .child(
            div()
                .flex()
                .flex_wrap()
                .child(tile(
                    paint,
                    fl!("usage-you-leverage"),
                    leverage,
                    fl!("usage-you-leverage-note"),
                ))
                .child(tile(
                    paint,
                    fl!("usage-you-active"),
                    parts::duration(now.active_ms),
                    note(
                        parts::change(now.active_ms, before.active_ms, range),
                        fl!("usage-you-active-note"),
                    ),
                ))
                .child(tile(
                    paint,
                    fl!("usage-you-agents"),
                    parts::duration(now.agent_ms),
                    note(
                        parts::change(now.agent_ms, before.agent_ms, range),
                        fl!("usage-you-agents-note"),
                    ),
                ))
                .when(summary.daily.days > 0, |row| {
                    row.child(tile(
                        paint,
                        fl!("usage-you-daily"),
                        parts::duration(summary.daily.active_ms),
                        fl!("usage-you-daily-note", days = summary.daily.days),
                    ))
                })
                .child(tile(
                    paint,
                    fl!("usage-you-prompts"),
                    parts::count(now.prompts.max(0) as u64),
                    note(
                        parts::change(now.prompts, before.prompts, range),
                        fl!("usage-you-prompts-note", sessions = now.sessions),
                    ),
                ))
                .child(tile(
                    paint,
                    fl!("usage-you-worktrees"),
                    parts::count(now.worktrees.max(0) as u64),
                    note(
                        parts::change(now.worktrees, before.worktrees, range),
                        fl!("usage-you-worktrees-note"),
                    ),
                ))
                .child(tile(
                    paint,
                    fl!("usage-you-streak"),
                    fl!("usage-you-streak-value", days = summary.streak.current),
                    fl!(
                        "usage-you-streak-note",
                        longest = summary.streak.longest,
                        active = now.active_days
                    ),
                )),
        )
}

/// The change when there was a span before, else what the tile means.
fn note(change: String, meaning: String) -> String {
    if change.is_empty() { meaning } else { change }
}

/// Words per prompt, words written, from the phone, with an image.
fn prompting(paint: &Paint, summary: &Summary) -> Div {
    let totals = &summary.totals;
    paint
        .card()
        .debug_selector(|| "usage-you-prompting".into())
        .child(
            div()
                .flex()
                .flex_wrap()
                .child(small_tile(
                    paint,
                    fl!("usage-you-median-words"),
                    parts::count(summary.median_words.max(0) as u64),
                ))
                .child(small_tile(
                    paint,
                    fl!("usage-you-words"),
                    parts::count(totals.words.max(0) as u64),
                ))
                .child(small_tile(
                    paint,
                    fl!("usage-you-phone"),
                    parts::count(totals.phone_prompts.max(0) as u64),
                ))
                .child(small_tile(
                    paint,
                    fl!("usage-you-images"),
                    parts::count(totals.image_prompts.max(0) as u64),
                )),
        )
}

/// Clicks, keystrokes, pointer travel, and the share run by shortcut.
fn hands(paint: &Paint, summary: &Summary, seen: &Day) -> Div {
    let app = app_now(summary, seen);
    let meters = app.pointer_meters.max(0.);
    let pointer = if meters >= 1000. {
        fl!("usage-you-km", km = format!("{:.1}", meters / 1000.))
    } else {
        fl!("usage-you-meters", meters = format!("{meters:.0}"))
    };
    let since = match &app.since {
        Some(day) => fl!("usage-you-hands-since", day = day.clone()),
        None => fl!("usage-you-hands-none"),
    };
    paint
        .card()
        .debug_selector(|| "usage-you-hands".into())
        .child(
            div()
                .flex()
                .flex_wrap()
                .child(small_tile(
                    paint,
                    fl!("usage-you-clicks"),
                    parts::count(app.clicks),
                ))
                .child(small_tile(
                    paint,
                    fl!("usage-you-keys"),
                    parts::count(app.keys),
                ))
                .child(small_tile(paint, fl!("usage-you-pointer"), pointer))
                .child(small_tile(
                    paint,
                    fl!("usage-you-shortcuts"),
                    format::percent(app.shortcuts as f64, app.keys as f64),
                )),
        )
        .child(paint.label(since))
}

/// The commands run most, from what the app saved.
fn commands(paint: &Paint, summary: &Summary) -> Div {
    let accent = parts::colors(paint).1;
    let rows: Vec<_> = summary
        .app
        .commands
        .iter()
        .map(|command| {
            (
                parts::command_name(&command.name),
                command.count as f64,
                parts::count(command.count),
                accent,
            )
        })
        .collect();
    if rows.is_empty() {
        return paint
            .card()
            .debug_selector(|| "usage-you-commands".into())
            .child(paint.label(fl!("usage-you-commands-none")));
    }
    parts::rows(paint, "usage-you-commands", rows)
}

/// Agent hours by project.
fn projects(paint: &Paint, summary: &Summary) -> Vec<(String, f64, String, u32)> {
    let color = parts::colors(paint).1;
    summary
        .projects
        .iter()
        .map(|share| {
            (
                share.label.clone(),
                share.count as f64,
                parts::duration(share.count),
                color,
            )
        })
        .collect()
}

/// Prompt counts as rows, named and colored by `look`.
fn shares(
    shares: &[Share],
    look: impl Fn(&Share) -> (String, u32),
) -> Vec<(String, f64, String, u32)> {
    shares
        .iter()
        .map(|share| {
            let (name, color) = look(share);
            (
                name,
                share.count as f64,
                fl!("usage-you-count", count = share.count),
                color,
            )
        })
        .collect()
}

/// A title over a value, two to a row.
fn small_tile(paint: &Paint, title: String, value: String) -> Div {
    div()
        .w(relative(0.5))
        .min_w(px(140.))
        .py_1()
        .pr_3()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(paint.label(title))
        .child(
            div()
                .text_size(px(paint.size * 1.25))
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
}

/// A heading over a card, half the row wide where there is room.
fn column(heading: Div, card: Div) -> Div {
    div()
        .flex_1()
        .min_w(px(360.))
        .flex()
        .flex_col()
        .gap_2()
        .child(heading)
        .child(card)
}
