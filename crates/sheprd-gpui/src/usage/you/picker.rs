//! Share on X in the Usage header, on every page: the button opens a
//! picker of the card's designs, each previewed as the card it shares,
//! drawn off the UI thread for the You span. Picking one shares it.

use super::app_now;
use crate::{SheprdWindow, config::corners, devices_overview::Look, i18n::fl, motion::pop_in};
use gpui::{prelude::*, *};
use sheprd_traces::habits::{Summary, card::Design};
use std::sync::Arc;

/// How wide the picker draws a landscape preview; portrait ones keep this
/// height's share.
const PREVIEW_WIDTH: f32 = 208.;
const PREVIEW_HEIGHT: f32 = 117.;

/// The picker, while open.
pub(crate) struct Picker {
    /// The summary the previews were drawn from. Sharing uses it too, so
    /// the shared card and text match the preview even when a background
    /// refresh replaces the page's summary while the picker is open.
    summary: Arc<Summary>,
    /// Each design's preview once drawn, in [`Design::ALL`]'s order.
    previews: Vec<Option<Arc<Image>>>,
    _drawing: Task<()>,
}

impl Picker {
    fn preview(&self, design: Design) -> Option<&Arc<Image>> {
        let index = Design::ALL.iter().position(|each| *each == design)?;
        self.previews.get(index)?.as_ref()
    }
}

/// A design's name and what it shows.
fn words(design: Design) -> (String, String) {
    match design {
        Design::Classic => (
            fl!("usage-you-design-classic"),
            fl!("usage-you-design-classic-note"),
        ),
        Design::Receipt => (
            fl!("usage-you-design-receipt"),
            fl!("usage-you-design-receipt-note"),
        ),
        Design::Story => (
            fl!("usage-you-design-story"),
            fl!("usage-you-design-story-note"),
        ),
        Design::Grid => (
            fl!("usage-you-design-grid"),
            fl!("usage-you-design-grid-note"),
        ),
    }
}

impl SheprdWindow {
    pub(crate) fn usage_share_picker_open(&self) -> bool {
        self.usage_you.picker.is_some()
    }

    /// Opens the picker at once and draws its previews in the background.
    fn open_usage_share_picker(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.usage_you.summary.clone() else {
            return;
        };
        let mut summary = (*shown).clone();
        summary.app = app_now(&shown, &self.usage_you.seen);
        let summary = Arc::new(summary);
        let drawn = summary.clone();
        let work = cx.background_executor().spawn(async move {
            Design::ALL.map(|design| {
                sheprd_traces::habits::card::png(&drawn, design)
                    .ok()
                    .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
            })
        });
        let drawing = cx.spawn(async move |this, cx| {
            let previews = work.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(picker) = &mut this.usage_you.picker {
                    picker.previews = previews.to_vec();
                    cx.notify();
                }
            });
        });
        self.usage_you.picker = Some(Picker {
            summary,
            previews: vec![None; Design::ALL.len()],
            _drawing: drawing,
        });
        cx.notify();
    }

    /// Opens the picker with its previews already drawn, for native
    /// captures that cannot wait for the background.
    #[cfg(feature = "integration-test")]
    pub(crate) fn open_usage_share_picker_drawn(&mut self, cx: &mut Context<Self>) {
        let Some(summary) = self.usage_you.summary.clone() else {
            return;
        };
        self.usage_you.picker = Some(Picker {
            summary: summary.clone(),
            previews: Design::ALL
                .map(|design| {
                    sheprd_traces::habits::card::png(&summary, design)
                        .ok()
                        .map(|png| Arc::new(Image::from_bytes(ImageFormat::Png, png)))
                })
                .to_vec(),
            _drawing: Task::ready(()),
        });
        cx.notify();
    }

    fn close_usage_share_picker(&mut self, cx: &mut Context<Self>) {
        if self.usage_you.picker.take().is_some() {
            cx.notify();
        }
    }

    /// The header's Share on X button, on every Usage page, with its picker.
    pub(crate) fn usage_share_button(&self, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = look.theme;
        let sharing = self.usage_you_sharing();
        let ready = self.usage_you.summary.is_some() && !sharing;
        let open = self.usage_share_picker_open();
        div()
            .id("usage-you-share")
            .debug_selector(|| "usage-you-share".into())
            .px(px(10.))
            .h(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.ink(theme.palette[4])))
            .text_color(rgb(theme.background))
            .text_size(look.small())
            .font_weight(FontWeight::SEMIBOLD)
            .when(ready, |button| {
                button
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.85))
                    // On press, as the suggestions chip does: a press on the
                    // button while open also closes the picker as a press
                    // outside it, and must not open it again.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if open {
                                this.close_usage_share_picker(cx);
                            } else {
                                this.open_usage_share_picker(cx);
                            }
                        }),
                    )
            })
            .when(!ready, |button| button.opacity(0.6))
            .child(
                svg()
                    .path("icons/x-logo.svg")
                    .size(px(11.))
                    .text_color(rgb(theme.background)),
            )
            .child(if sharing {
                fl!("usage-you-sharing")
            } else if self.usage_you.summary.is_none() {
                fl!("usage-you-share-loading")
            } else {
                fl!("usage-you-share")
            })
            .when(open, |button| {
                // From the button's bottom-right corner, so the picker opens
                // below it rather than over the header.
                button.relative().child(
                    div().absolute().top_full().right_0().child(
                        deferred(
                            anchored()
                                .anchor(Anchor::TopRight)
                                .snap_to_window_with_margin(px(8.))
                                .child(pop_in(
                                    self.usage_share_picker(look, cx),
                                    "usage-share-picker",
                                )),
                        )
                        .with_priority(1),
                    ),
                )
            })
    }

    fn usage_share_picker(&self, look: &Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = look.theme;
        let chosen = self.usage_you.design;
        let tiles = Design::ALL.map(|design| {
            let (name, note) = words(design);
            let (width, height) = design.size();
            let preview_height = PREVIEW_HEIGHT;
            let preview_width = if width >= height {
                PREVIEW_WIDTH
            } else {
                PREVIEW_HEIGHT * width as f32 / height as f32
            };
            let preview = self
                .usage_you
                .picker
                .as_ref()
                .and_then(|picker| picker.preview(design).cloned());
            div()
                .id(SharedString::from(format!(
                    "usage-share-design-{}",
                    design.as_str()
                )))
                .debug_selector(move || format!("usage-share-design-{}", design.as_str()))
                .w(px(PREVIEW_WIDTH + 16.))
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .rounded(px(corners::CONTROL))
                .border_1()
                .border_color(rgb(if design == chosen {
                    theme.ink(theme.palette[4])
                } else {
                    theme.active
                }))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.active)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    let Some(picker) = this.usage_you.picker.take() else {
                        return;
                    };
                    cx.notify();
                    this.share_usage_you(design, picker.summary, cx);
                }))
                .child(
                    div()
                        .h(px(preview_height))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(px(preview_width))
                                .h(px(preview_height))
                                .rounded(px(4.))
                                .overflow_hidden()
                                .bg(rgb(theme.active))
                                .when_some(preview, |frame, image| {
                                    frame.child(
                                        img(image).size_full().object_fit(ObjectFit::Contain),
                                    )
                                }),
                        ),
                )
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(
                    div()
                        .text_size(look.small())
                        .text_color(rgb(theme.subtext()))
                        .child(note),
                )
        });
        div()
            .id("usage-share-picker")
            .debug_selector(|| "usage-share-picker".into())
            .occlude()
            .mt_1()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .text_size(px(look.ui.size))
            .font_weight(FontWeight::NORMAL)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_usage_share_picker(cx)))
            .child(
                div()
                    .px_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("usage-you-design-title")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .max_w(px(2. * (PREVIEW_WIDTH + 16.) + 8.))
                    .children(tiles),
            )
    }
}

#[cfg(test)]
mod tests {
    use crate::sidebar::layout_tests::fixture_window;
    use gpui::TestAppContext;
    use sheprd_traces::habits::Summary;
    use std::sync::Arc;

    #[gpui::test]
    fn picker_keeps_the_summary_it_previewed_after_a_refresh(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(fixture_window);
        let previewed = Summary {
            since: 1,
            ..Summary::default()
        };
        let refreshed = Summary {
            since: 2,
            ..Summary::default()
        };
        view.update(cx, |view, cx| {
            view.usage_you.summary = Some(Arc::new(previewed.clone()));
            view.open_usage_share_picker(cx);
            // A background read lands while the picker is open.
            view.usage_you.summary = Some(Arc::new(refreshed));
            let shared = view
                .usage_you
                .picker
                .as_ref()
                .map(|picker| picker.summary.since);
            assert_eq!(shared, Some(previewed.since));
        });
    }
}
