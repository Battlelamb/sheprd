//! What happened lately, on every machine or on one.

use super::{
    shell::{AppView, empty},
    theme::Palette,
    widgets::icon,
};
use gpui::{Div, FontWeight, div, prelude::*, px};
use sheprd_vm_menubar::activity;

impl AppView {
    /// The newest `limit` lines, about `machine` alone when one is given.
    pub(crate) fn activity(&self, machine: Option<&str>, limit: usize, colors: &Palette) -> Div {
        let Some(history) = &self.data.history else {
            return empty("Reading history…", colors);
        };
        let lines = activity::lines(&history.events, machine, limit);
        if lines.is_empty() {
            return empty("Nothing in the last day.", colors);
        }
        let last = lines.len() - 1;
        div().children(lines.iter().enumerate().map(|(index, line)| {
            let mut what = line.what();
            if machine.is_none()
                && let Some(on) = &line.machine
            {
                what = format!("{what} · {on}");
            }
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(9.))
                .when(index != last, |row| {
                    row.border_b_1().border_color(colors.line)
                })
                .child(icon(
                    line.who
                        .as_ref()
                        .map_or("icons/computer.svg", |who| who.icon),
                    colors.sub,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(line.subject().to_owned()),
                                )
                                .child(div().min_w_0().truncate().child(what)),
                        )
                        .children(line.who.as_ref().and_then(|who| who.place_label()).map(
                            |place| {
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(colors.sub)
                                    .child(place)
                            },
                        )),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(colors.faint)
                        .child(self.clock.moment(line.at_ms, self.data.now_ms)),
                )
        }))
    }
}
