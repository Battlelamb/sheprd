//! The selected item beside the list: what it looks like, its whole
//! caption, what can be done with it, and where it came from.
use super::{
    Act, Page,
    view::{INSPECTOR, about, day, kind_icon, label, source, time},
};
use crate::{SheprdWindow, config::corners, i18n::fl, orchestrator::Look};
use chrono::Local;
use gpui::{prelude::*, *};
use sheprd_library::{Author, Item, Kind};

impl SheprdWindow {
    pub(super) fn render_library_inspector(
        &self,
        look: &Look,
        page: &Page,
        beside: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &look.theme;
        let column = div()
            .id("library-inspector")
            .debug_selector(|| "library-inspector".into())
            .h_full()
            .min_h_0()
            .overflow_y_scroll()
            .border_color(rgb(theme.active))
            .when(beside, |column| {
                column.flex_none().w(px(INSPECTOR)).border_l_1()
            })
            .when(!beside, |column| column.flex_1().min_w_0())
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.));
        let Some(item) = page.selected_item() else {
            return column.into_any_element();
        };
        let thumb = page
            .loaded
            .as_ref()
            .and_then(|loaded| loaded.thumbs.get(&item.id));
        let preview = div()
            .flex_none()
            .w_full()
            .h(px(230.))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .child(match thumb {
                Some(image) => img(image.clone())
                    .size_full()
                    .rounded(px(corners::PANEL))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => look.icon(kind_icon(item.kind), 40., theme.muted),
            });
        let under = about(item);
        column
            .when(!beside, |column| {
                column.child(
                    look.compact_button("library-back", fl!("library-back"))
                        .debug_selector(|| "library-back".into())
                        .self_start()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(page) = &mut this.library.page {
                                page.inspecting = false;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(self.library_preview(preview, item, "inspector", cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(look.ui.size + 1.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label(item)),
                    )
                    .when(!under.is_empty(), |text| {
                        text.child(
                            div()
                                .text_color(rgb(theme.subtext()))
                                .text_size(look.small())
                                .child(under),
                        )
                    }),
            )
            .child(self.library_actions(look, item, cx))
            .children((!item.kept && item.kind != Kind::Link).then(|| {
                look.muted(fl!("library-purged"))
                    .debug_selector(|| "library-purged".into())
            }))
            .child(facts(look, item))
            .into_any_element()
    }

    fn library_actions(&self, look: &Look, item: &Item, cx: &mut Context<Self>) -> Div {
        let shown = item.clone();
        let button = |id: &'static str, text: String, act: Act| {
            let target = item.clone();
            let busy = self.library.fetching == Some((item.id, act));
            let text = if busy { fl!("library-fetching") } else { text };
            look.button(id, text, false)
                .debug_selector(move || id.into())
                .when(busy, |button| button.opacity(0.6))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.act_on_library_item(&target, act, window, cx);
                }))
        };
        let link = item.kind == Kind::Link;
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .child(
                look.button("library-show-chat", fl!("library-show-chat"), true)
                    .debug_selector(|| "library-show-chat".into())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_library_chat(&shown, window, cx);
                    })),
            )
            .when(link || item.kept, |row| {
                row.child(button("library-open", fl!("library-open"), Act::Open))
                    .when(!link, |row| {
                        row.child(button("library-save", fl!("library-save"), Act::Save))
                    })
                    .child(button("library-copy", fl!("library-copy"), Act::Copy))
            })
    }
}

fn facts(look: &Look, item: &Item) -> Div {
    let theme = &look.theme;
    let today = Local::now().date_naive();
    let safe = |text: &str| crate::notifications::safe_text(text, 300);
    let sender = match item.author {
        Author::User => fl!("library-you"),
        Author::Agent => item
            .source
            .agent
            .parse::<sheprd_chat_protocol::Agent>()
            .map_or_else(
                |_| safe(&item.source.agent),
                |agent| agent.display_name().to_owned(),
            ),
    };
    let rows = [
        (fl!("library-sent-by"), Some(sender)),
        (fl!("library-chat"), Some(safe(&item.source.chat))),
        (fl!("library-computer"), Some(safe(&item.host.label))),
        (
            fl!("library-repository"),
            item.source.repository.as_deref().map(safe),
        ),
        (
            fl!("library-sent"),
            Some(format!(
                "{}, {}",
                day(super::model::day_of(item.at), today),
                time(item.at)
            )),
        ),
        (
            fl!("library-shared"),
            (item.shared > 1).then(|| fl!("library-shared-times", count = item.shared)),
        ),
    ];
    div()
        .pt(px(12.))
        .border_t_1()
        .border_color(rgb(theme.active))
        .flex()
        .flex_col()
        .gap(px(6.))
        .text_size(look.small())
        .children(rows.into_iter().filter_map(|(name, value)| {
            let value = value.filter(|value| !value.is_empty())?;
            Some(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(look.column(86.)))
                            .text_color(rgb(theme.muted))
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().child(value)),
            )
        }))
}

/// A small line for the chat rail: the item and when it was sent.
pub(crate) fn line(look: &Look, item: &Item) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().child(label(item)))
        .child(if item.kind == Kind::Link || item.kind == Kind::File {
            look.muted(about(item)).truncate()
        } else {
            source(look, item)
        })
}
