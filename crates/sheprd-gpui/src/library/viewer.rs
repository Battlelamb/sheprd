//! Browse the current Library results, using the grid's thumbnails and
//! the same bounded, cancellable full-size read as Shared here.
use super::{Error, Page, drawable, kind_icon, label, model::Row};
use crate::{
    SheprdWindow,
    chat::visual::Drawn,
    config::corners,
    i18n::{Localize as _, fl},
    orchestrator::Look,
};
use gpui::{prelude::*, *};
use sheprd_library::Item;
use uuid::Uuid;

const STRIP: usize = 13;
const STEP: f32 = 64.;

pub(super) struct Viewer {
    index: usize,
    actual: bool,
    drawn: Option<Result<Drawn, Error>>,
}

pub(crate) fn release_picture(drawn: Drawn, cx: &mut App) {
    let texture = drawn.texture;
    cx.defer(move |cx| cx.drop_image(texture, None));
}

impl Viewer {
    fn release(self, cx: &mut App) {
        if let Some(Ok(drawn)) = self.drawn {
            release_picture(drawn, cx);
        }
    }

    fn range(&self, total: usize, count: usize) -> std::ops::Range<usize> {
        let start = self
            .index
            .saturating_sub(count / 2)
            .min(total.saturating_sub(count));
        start..(start + count).min(total)
    }
}

impl Page {
    fn picture(&self, index: usize) -> Option<&Item> {
        self.items().get(*self.pictures.get(index)?)
    }
}

impl SheprdWindow {
    /// Only the image opens the viewer. The caption still selects the card.
    pub(super) fn library_preview(
        &self,
        preview: Div,
        item: &Item,
        source: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !drawable(item) {
            return preview.into_any_element();
        }
        let id = item.id;
        let name = format!("library-{source}-preview-{id}");
        preview
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name.clone())
            .role(Role::Button)
            .aria_label(label(item))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                let focus = this
                    .activity
                    .section_focus
                    .get_or_insert_with(|| cx.focus_handle());
                window.focus(focus, cx);
                this.show_library_picture(id, cx);
            }))
            .into_any_element()
    }

    fn show_library_picture(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let Some(index) = page.pictures.iter().position(|&i| page.items()[i].id == id) else {
            return;
        };
        page.selected = Some(id);
        page.choosing = None;
        if let Some(old) = page.viewer.replace(Viewer {
            index,
            actual: false,
            drawn: None,
        }) {
            old.release(cx);
            self.cancel_shared_read(None);
        }
        self.prepare_library_strip(cx);
        self.start_shared_read(None, cx);
        cx.notify();
    }

    /// A refresh can insert newer items ahead of the current picture.
    pub(super) fn refresh_library_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        if page.viewer.is_none() {
            return;
        }
        let Some(index) = page
            .pictures
            .iter()
            .position(|&i| Some(page.items()[i].id) == page.selected)
        else {
            self.close_library_viewer(cx);
            return;
        };
        if let Some(viewer) = &mut page.viewer {
            viewer.index = index;
        }
        self.prepare_library_strip(cx);
    }

    pub(super) fn prepare_library_strip(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let Some(viewer) = &page.viewer else { return };
        let index = viewer.index;
        let total = page.pictures.len();
        let visible = viewer
            .range(total, STRIP)
            .filter_map(|i| page.picture(i).map(|item| item.id))
            .collect();
        page.keep_thumbnails(visible, cx);
        if total - index <= STRIP / 2 + 1
            && !page.stale
            && page
                .loaded
                .as_ref()
                .is_some_and(|loaded| page.media_loaded < loaded.listing.counts.media as usize)
        {
            self.load_older_library_items(cx);
        }
    }

    pub(crate) fn pending_library_picture(&self) -> Option<&Item> {
        let page = self.library.page.as_ref()?;
        let viewer = page.viewer.as_ref()?;
        page.picture(viewer.index)
            .filter(|_| viewer.drawn.is_none())
    }

    pub(crate) fn finish_library_picture(
        &mut self,
        id: Uuid,
        drawn: Result<Drawn, Error>,
        cx: &mut App,
    ) {
        if let Some(page) = &mut self.library.page
            && page.selected == Some(id)
            && let Some(viewer) = &mut page.viewer
        {
            if let Some(Ok(old)) = viewer.drawn.replace(drawn) {
                release_picture(old, cx);
            }
        } else if let Ok(unused) = drawn {
            release_picture(unused, cx);
        }
    }

    pub(super) fn close_library_viewer(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.library.page else {
            return;
        };
        let Some(viewer) = page.viewer.take() else {
            return;
        };
        viewer.release(cx);
        page.inspecting = false;
        // Older pages extend the picture strip without rebuilding hidden grid rows.
        if page.laid_out != page.items().len() {
            let top = page.list.logical_scroll_top();
            page.relay();
            page.list.scroll_to(top);
        }
        if let Some(index) = page
            .items()
            .iter()
            .position(|item| Some(item.id) == page.selected)
            && let Some(row) = page
                .rows
                .iter()
                .position(|row| matches!(row, Row::Cards(cards) if cards.contains(&index)))
            && (page.list.item_is_above_viewport(row) != Some(false)
                || page.list.item_is_below_viewport(row) != Some(false))
        {
            page.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
        self.cancel_shared_read(None);
        cx.notify();
    }

    fn step_library_viewer(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(page) = &self.library.page else {
            return;
        };
        if let Some(viewer) = &page.viewer
            && let Some(index) = viewer.index.checked_add_signed(delta)
            && let Some(item) = page.picture(index)
        {
            self.show_library_picture(item.id, cx);
        }
    }

    pub(crate) fn library_viewer_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .library
            .page
            .as_ref()
            .is_none_or(|page| page.viewer.is_none())
        {
            return;
        }
        if !event.keystroke.modifiers.modified() {
            match event.keystroke.key.as_str() {
                "escape" => self.close_library_viewer(cx),
                "left" => self.step_library_viewer(-1, cx),
                "right" => self.step_library_viewer(1, cx),
                _ => {}
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    pub(super) fn render_library_viewer(
        &self,
        look: &Look,
        page: &Page,
        viewer: &Viewer,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some(item) = page.picture(viewer.index) else {
            return div();
        };
        let total = page.pictures.len();
        let position = fl!(
            "chat-viewer-position",
            index = viewer.index + 1,
            total = total
        );
        let zoom = if viewer.actual {
            fl!("library-viewer-fit")
        } else {
            fl!("library-viewer-actual")
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .child(
                look.icon_button(
                    "library-viewer-close",
                    "icons/close.svg",
                    fl!("orchestrator-close"),
                )
                .debug_selector(|| "library-viewer-close".into())
                .on_click(cx.listener(|this, _, _, cx| this.close_library_viewer(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label(item)),
            )
            .child(look.muted(position).flex_none())
            .child(
                look.compact_button("library-viewer-zoom", zoom)
                    .debug_selector(|| "library-viewer-zoom".into())
                    .when(!matches!(viewer.drawn, Some(Ok(_))), |b| {
                        b.opacity(0.45).cursor_default()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(viewer) = this
                            .library
                            .page
                            .as_mut()
                            .and_then(|page| page.viewer.as_mut())
                            && matches!(viewer.drawn, Some(Ok(_)))
                        {
                            viewer.actual = !viewer.actual;
                            cx.notify();
                        }
                    })),
            );
        let stage = div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(look.theme.surface));
        let stage = match &viewer.drawn {
            Some(Ok(drawn)) => {
                let image =
                    img(drawn.texture.clone()).debug_selector(|| "library-viewer-picture".into());
                if viewer.actual {
                    stage.child(
                        div()
                            .id("library-viewer-scroll")
                            .size_full()
                            .overflow_scroll()
                            .child(
                                div()
                                    .flex()
                                    .min_w_full()
                                    .min_h_full()
                                    .w(px(drawn.width))
                                    .h(px(drawn.height))
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        image.flex_none().w(px(drawn.width)).h(px(drawn.height)),
                                    ),
                            ),
                    )
                } else {
                    stage.child(image.size_full().object_fit(ObjectFit::Contain))
                }
            }
            state => {
                let (selector, note) = match state {
                    Some(Err(error)) => {
                        let error = match error {
                            Error::Picture(error) => error.localize(),
                            error => error.to_string(),
                        };
                        (
                            "library-viewer-failed",
                            fl!("chat-visual-image-failed", error = error),
                        )
                    }
                    _ => ("library-viewer-loading", fl!("chat-visual-loading")),
                };
                stage
                    .children(
                        page.loaded
                            .as_ref()
                            .and_then(|loaded| loaded.thumbs.get(&item.id))
                            .map(|thumb| {
                                img(thumb.clone())
                                    .absolute()
                                    .inset_0()
                                    .size_full()
                                    .object_fit(ObjectFit::Contain)
                            }),
                    )
                    .child(
                        div()
                            .debug_selector(move || selector.into())
                            .px_3()
                            .py_2()
                            .max_w_full()
                            .bg(rgb(look.theme.background))
                            .rounded(px(corners::CONTROL))
                            .child(note),
                    )
            }
        };
        div()
            .debug_selector(|| "library-viewer".into())
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(stage)
            .when(total > 1, |body| {
                body.child(self.library_filmstrip(look, page, viewer, width, cx))
            })
    }

    fn library_filmstrip(
        &self,
        look: &Look,
        page: &Page,
        viewer: &Viewer,
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let total = page.pictures.len();
        let count = (((width - 100.) / STEP) as usize).clamp(1, STRIP);
        let arrow = |name: &'static str,
                     icon,
                     title: String,
                     delta: isize,
                     enabled: bool,
                     cx: &mut Context<Self>| {
            look.icon_button(name, icon, title)
                .size(px(32.))
                .debug_selector(move || name.into())
                .when(!enabled, |b| b.opacity(0.35).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| this.step_library_viewer(delta, cx)))
        };
        let previous = arrow(
            "library-previous",
            "icons/chevron-left.svg",
            fl!("chat-viewer-previous"),
            -1,
            viewer.index > 0,
            cx,
        );
        let next = arrow(
            "library-next",
            "icons/chevron-right.svg",
            fl!("chat-viewer-next"),
            1,
            viewer.index + 1 < total,
            cx,
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .py_3()
            .child(previous)
            .children(viewer.range(total, count).filter_map(|index| {
                let item = page.picture(index)?;
                let id = item.id;
                let thumb = page.loaded.as_ref()?.thumbs.get(&id);
                let selected = viewer.index == index;
                let name = format!("library-thumbnail-{id}");
                Some(
                    div()
                        .id(SharedString::from(name.clone()))
                        .debug_selector(move || name.clone())
                        .role(Role::Button)
                        .aria_label(label(item))
                        .w(px(STEP - 6.))
                        .h(px(46.))
                        .rounded(px(corners::CONTROL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .border_2()
                        .border_color(rgb(if selected {
                            look.theme.primary()
                        } else {
                            look.theme.active
                        }))
                        .p(px(2.))
                        .cursor_pointer()
                        .when(!selected, |cell| {
                            cell.opacity(0.7).hover(|style| style.opacity(1.))
                        })
                        .child(match thumb {
                            Some(thumb) => img(thumb.clone())
                                .size_full()
                                .rounded(px(corners::SMALL))
                                .object_fit(ObjectFit::Cover)
                                .into_any_element(),
                            None => look.icon(kind_icon(item.kind), 18., look.theme.muted),
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !selected {
                                this.show_library_picture(id, cx);
                            }
                        })),
                )
            }))
            .child(next)
    }
}
