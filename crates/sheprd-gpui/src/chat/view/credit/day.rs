//! The last 24 clock hours of plan credit as bars at the end of the credit
//! line. The label beside them gives the day's total, and while a bar is
//! hovered, that hour's use. The label keeps one width, so hovering never
//! moves the bars.
// i18n: migrated

use crate::i18n::fl;
use gpui::{prelude::*, *};
use sheprd_traces::credit::chat::Day;

const BAR_WIDTH: f32 = 4.;
const BAR_GAP: f32 = 1.;
const HEIGHT: f32 = 14.;
/// The label's width in text heights: room for `14:00 · 12.4M tok`.
const LABEL_EMS: f32 = 8.;

/// The bars and their label, keeping which bar the pointer is on.
#[derive(IntoElement)]
pub(super) struct DayBars {
    pub id: SharedString,
    pub day: Day,
    pub text_size: Pixels,
    /// The running hour's bar, or the hovered one.
    pub bright: u32,
    pub dim: u32,
    pub label: u32,
    pub hovered_label: u32,
}

/// `14:00` for an hour's start, in the viewer's time.
fn clock(start: i64) -> String {
    chrono::DateTime::from_timestamp_millis(start)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

/// What the label says while `hovered` (or no bar) is under the pointer.
pub(super) fn label(day: &Day, hovered: Option<usize>) -> String {
    match hovered.and_then(|index| Some((index, day.hours.get(index)?))) {
        Some((index, hour)) if index + 1 == day.hours.len() => {
            fl!("chat-credit-day-now", amount = hour.amount.clone())
        }
        Some((_, hour)) => fl!(
            "chat-credit-day-hour",
            time = clock(hour.start),
            amount = hour.amount.clone()
        ),
        None => fl!("chat-credit-day", amount = day.total.clone()),
    }
}

impl RenderOnce for DayBars {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let hover = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<usize>);
        let hovered = (*hover.read(cx)).filter(|index| *index < self.day.hours.len());
        let top = self
            .day
            .hours
            .iter()
            .fold(0_f64, |top, hour| top.max(hour.used));
        let last = self.day.hours.len().saturating_sub(1);
        let bars = self.day.hours.iter().enumerate().map(|(index, hour)| {
            let tall = if top > 0. {
                (f64::from(HEIGHT) * hour.used / top).max(1.) as f32
            } else {
                1.
            };
            let lit = hovered.map_or(index == last, |hovered| hovered == index);
            let hover = hover.clone();
            div()
                .id(SharedString::from(format!("{}-{index}", self.id)))
                .flex_none()
                // The column takes the gap too, so the pointer is always on
                // some hour while it crosses the bars.
                .w(px(BAR_WIDTH + BAR_GAP))
                .pr(px(BAR_GAP))
                .h(px(HEIGHT))
                .flex()
                .items_end()
                .on_hover(move |inside, _, cx| {
                    hover.update(cx, |hovered, cx| {
                        if *inside {
                            *hovered = Some(index);
                        } else if *hovered == Some(index) {
                            *hovered = None;
                        }
                        cx.notify();
                    });
                })
                .child(div().w_full().h(px(tall)).rounded_t(px(1.)).bg(rgb(if lit {
                    self.bright
                } else {
                    self.dim
                })))
        });
        div()
            .debug_selector(|| "chat-credit-day".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .child(
                div()
                    .debug_selector(|| "chat-credit-day-bars".into())
                    .flex()
                    .items_end()
                    .children(bars),
            )
            .child(
                div()
                    .when(hovered.is_some(), |label| {
                        label.debug_selector(|| "chat-credit-day-hovered".into())
                    })
                    .w(self.text_size * LABEL_EMS)
                    .truncate()
                    .text_color(rgb(if hovered.is_some() {
                        self.hovered_label
                    } else {
                        self.label
                    }))
                    .child(label(&self.day, hovered)),
            )
    }
}
