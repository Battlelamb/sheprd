//! Optional ignored files are discovered only when requested, on the same
//! cancellable worker lane as the rest of the review.
use super::*;
use crate::teleport::ignored::Files;

#[derive(Default)]
pub(super) enum Scan {
    #[default]
    Idle,
    Pending,
    Failed(String),
    Ready,
}

impl Teleport {
    pub(super) fn scan(&mut self) {
        let Stage::Ready(candidate, review) = &self.stage else {
            return;
        };
        if !matches!(self.scan, Scan::Idle | Scan::Failed(_)) {
            return;
        }
        let from = self.source.place.host.clone();
        let to = candidate.place.host.clone();
        let checkout = review.checkout.clone();
        self.scan = Scan::Pending;
        self.restart(move |sender, cancelled| {
            let result = Files::scan(&from, &checkout, &to, cancelled);
            let _ = sender.send(Event::Scanned(result));
        });
    }

    pub(super) fn includes_files(&self) -> bool {
        matches!(&self.stage, Stage::Ready(_, review) if review.ignored.entries().iter().any(|file| file.selected()))
    }

    pub(super) fn can_confirm(&self) -> bool {
        matches!(&self.stage, Stage::Ready(_, review) if !review.ignored.over_limit())
            && !matches!(self.scan, Scan::Pending)
    }
}

impl SheprdWindow {
    pub(super) fn render_ignored_files(
        &self,
        teleport: &Teleport,
        review: &Review,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let muted = rgb(theme.subtext());
        let danger = crate::menu::danger(theme);
        let scan = &teleport.scan;
        let section = div().flex_none().flex().flex_col().gap(px(5.)).min_w_0();
        match scan {
            Scan::Idle | Scan::Failed(_) => {
                let failed = matches!(scan, Scan::Failed(_));
                return section
                    .child(
                        div()
                            .id("teleport-scan")
                            .debug_selector(|| "teleport-scan".into())
                            .cursor_pointer()
                            .text_color(crate::menu::accent(theme))
                            .when(teleport.selected.is_some(), |row| {
                                row.bg(rgb(theme.active)).underline()
                            })
                            .hover(|row| row.underline())
                            .child(if failed {
                                fl!("teleport-files-retry")
                            } else {
                                fl!("teleport-files-choose")
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(teleport) = &mut this.teleport {
                                    window.focus(&this.menu.focus, cx);
                                    teleport.scan();
                                    cx.notify();
                                }
                            })),
                    )
                    .when_some(
                        if let Scan::Failed(error) = scan {
                            Some(error)
                        } else {
                            None
                        },
                        |section, error| {
                            section.child(
                                div()
                                    .text_color(danger)
                                    .child(fl!("teleport-files-failed", error = error.as_str())),
                            )
                        },
                    );
            }
            Scan::Pending => return section.child(fl!("teleport-files-scanning")),
            Scan::Ready => {}
        }
        let files = &review.ignored;
        if files.entries().is_empty() {
            return section.child(div().text_color(muted).child(fl!("teleport-files-empty")));
        }
        let count = files.entries().iter().filter(|f| f.selected()).count();
        let mut rows = div().flex().flex_col();
        for (index, file) in files.entries().iter().enumerate() {
            rows = rows.child(
                div()
                    .id(("teleport-file", index))
                    .flex_none()
                    .when(teleport.selected == Some(index), |row| {
                        row.bg(rgb(theme.active))
                    })
                    .debug_selector(move || format!("teleport-file-{index}"))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(4.))
                    .px(px(6.))
                    .cursor_pointer()
                    .hover(|row| row.bg(rgb(theme.active)))
                    .child(crate::toggles::checkbox(
                        theme,
                        self.config.ui.size + 2.,
                        file.selected(),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(file.path().to_owned()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(muted)
                            .child(fl!("teleport-files-bytes", bytes = file.size())),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(Teleport {
                            stage: Stage::Ready(_, review),
                            selected,
                            ..
                        }) = &mut this.teleport
                        {
                            window.focus(&this.menu.focus, cx);
                            *selected = None;
                            review.ignored.toggle(index);
                            cx.notify();
                        }
                    })),
            );
        }
        section
            .child(div().font_weight(FontWeight::SEMIBOLD).child(fl!(
                "teleport-files-summary",
                count = count,
                total = files.entries().len(),
                bytes = files.selected_bytes()
            )))
            .child(div().text_color(muted).child(fl!("teleport-files-hint")))
            .child(
                rows.id("teleport-files")
                    .debug_selector(|| "teleport-files".into())
                    .max_h(px(145.))
                    .overflow_y_scroll()
                    .track_scroll(&teleport.file_scroll),
            )
            .when(files.truncated(), |section| {
                section.child(
                    div()
                        .text_color(muted)
                        .child(fl!("teleport-files-truncated")),
                )
            })
            .when(files.over_limit(), |section| {
                section.child(div().text_color(danger).child(fl!("teleport-files-limit")))
            })
    }
}
