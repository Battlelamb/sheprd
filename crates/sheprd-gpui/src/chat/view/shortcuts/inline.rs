//! Inline `/` completion popover with category filter tabs and full scrolling.

use super::{PaletteRow, stage_hint, title};
use crate::chat::{
    chats::ChatPane,
    shortcuts::{Category, Completion},
};
use crate::i18n::fl;
use crate::{
    SheprdWindow,
    config::{corners, mix},
};
use gpui::{prelude::*, *};

/// Maximum width of the inline `/` completion popover.
const INLINE_WIDTH: f32 = 520.;

const INLINE_CATEGORIES: [Category; 3] =
    [Category::Commands, Category::Shortcuts, Category::Skills];

fn tab_selector(category: Option<Category>) -> &'static str {
    match category {
        None => "chat-completions-tab-all",
        Some(Category::Commands) => "chat-completions-tab-commands",
        Some(Category::Shortcuts) => "chat-completions-tab-shortcuts",
        Some(Category::Skills) => "chat-completions-tab-skills",
    }
}

fn tab_label(category: Option<Category>) -> String {
    match category {
        None => fl!("chat-shortcuts-palette-filter-all"),
        Some(cat) => title(cat),
    }
}

fn count_category(rows: &[Completion<'_>], category: Category) -> usize {
    rows.iter().filter(|row| row.category() == category).count()
}

impl SheprdWindow {
    fn inline_filter_tabs(
        &self,
        chat: &ChatPane,
        all_found: &[Completion<'_>],
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let active = chat.palette.inline_category;
        let present = INLINE_CATEGORIES
            .iter()
            .filter(|&&cat| count_category(all_found, cat) > 0)
            .count();
        if present < 2 && active.is_none() {
            return None;
        }
        let theme = &self.theme;
        let small = self.chat_small_text();
        let count_size = (small - px(1.)).max(px(10.));
        let chrome_bg = mix(theme.surface, theme.background, 40);
        let active_bg = mix(theme.surface, theme.primary(), 14);
        let mut pills: Vec<AnyElement> = Vec::new();
        let tabs = std::iter::once((None, all_found.len())).chain(
            INLINE_CATEGORIES
                .into_iter()
                .map(|cat| (Some(cat), count_category(all_found, cat)))
                .filter(|&(cat, count)| count > 0 || active == cat),
        );
        for (cat, count) in tabs {
            let selected = active == cat;
            let selector = tab_selector(cat);
            let pane = chat.target.pane_id.clone();
            pills.push(
                div()
                    .id(selector)
                    .debug_selector(move || selector.into())
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .text_size(small)
                    .when(selected, |pill| {
                        pill.bg(rgb(active_bg))
                            .text_color(rgb(theme.primary()))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, |pill| {
                        pill.text_color(rgb(theme.subtext()))
                            .font_weight(FontWeight::MEDIUM)
                            .hover(|pill| {
                                pill.bg(rgb(theme.active)).text_color(rgb(theme.foreground))
                            })
                    })
                    .child(tab_label(cat))
                    .child(
                        div()
                            .text_size(count_size)
                            .opacity(0.75)
                            .child(count.to_string()),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.select_chat_inline_category(&pane, cat, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        Some(
            div()
                .id("chat-completions-tabs")
                .debug_selector(|| "chat-completions-tabs".into())
                .role(Role::TabList)
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(3.))
                .px(px(6.))
                .py(px(5.))
                .bg(rgb(chrome_bg))
                .border_b_1()
                .border_color(rgb(theme.active))
                .children(pills),
        )
    }

    pub(super) fn render_chat_inline_completions(
        &self,
        chat: &ChatPane,
        all_found: &[Completion<'_>],
        found: &[Completion<'_>],
        below: bool,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let meta_size = (small - px(1.)).max(px(10.));
        let chrome_bg = mix(theme.surface, theme.background, 40);
        let selected = chat.completion.min(found.len().saturating_sub(1));
        let sends_shortcut = chat.shortcut_sends_immediately(cx);
        let grouped = chat.palette.inline_category.is_none();
        let mut rows: Vec<AnyElement> = Vec::new();
        if found.is_empty() {
            rows.push(
                div()
                    .debug_selector(|| "chat-completions-empty".into())
                    .px(px(8.))
                    .py(px(10.))
                    .text_size(small)
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-settings-no-match"))
                    .into_any_element(),
            );
        } else {
            let mut previous = None;
            let mut number = 0;
            for (index, row) in found.iter().copied().enumerate() {
                let group = row.category();
                if grouped && previous != Some(group) {
                    let count = count_category(found, group);
                    rows.push(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.))
                            .pt(if previous.is_some() { px(7.) } else { px(3.) })
                            .pb(px(2.))
                            .text_size(meta_size)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.muted))
                            .child(title(group))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .child(count.to_string()),
                            )
                            .into_any_element(),
                    );
                    previous = Some(group);
                    number = 0;
                }
                rows.push(
                    self.palette_row(
                        chat,
                        row,
                        PaletteRow {
                            quick: false,
                            index,
                            number,
                            selected: index == selected,
                            sends_shortcut,
                        },
                        cx,
                    )
                    .into_any_element(),
                );
                number += 1;
            }
        }
        let show_stage_hint = found
            .get(selected)
            .is_some_and(|row| matches!(row, Completion::Shortcut(_)));
        let tabs = self.inline_filter_tabs(chat, all_found, cx);
        let max = super::super::composer::popover_max_height(chat, below, height, px(340.), cx);
        div()
            .absolute()
            .when(below, |frame| frame.top_0().max_h_full().flex().flex_col())
            .when(!below && chat.long_form.open, |frame| frame.bottom(px(66.)))
            .when(!below && !chat.long_form.open, |frame| {
                frame.bottom(relative(1.))
            })
            .left(px(12.))
            .right(px(12.))
            .max_w(px(INLINE_WIDTH))
            .child(
                div()
                    .id("chat-shortcuts-popover")
                    .debug_selector(|| "chat-completions".into())
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .max_h(max)
                    .rounded(px(corners::CONTROL))
                    .border_1()
                    .border_color(rgb(theme.active))
                    .bg(rgb(theme.surface))
                    .shadow_md()
                    .overflow_hidden()
                    .children(tabs)
                    .child(
                        div()
                            .id("chat-shortcuts-rows")
                            .debug_selector(|| "chat-completions-rows".into())
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .p(px(4.))
                            .overflow_y_scroll()
                            .track_scroll(&chat.palette.scroll)
                            .children(rows),
                    )
                    .child(
                        div()
                            .debug_selector(|| "chat-completions-footer".into())
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(5.))
                            .border_t_1()
                            .border_color(rgb(theme.active))
                            .bg(rgb(chrome_bg))
                            .text_size(meta_size)
                            .text_color(rgb(theme.muted))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .truncate()
                                    .child(fl!("chat-shortcuts-palette-hint-navigate"))
                                    .when(show_stage_hint, |hints| hints.child(stage_hint())),
                            )
                            .child(
                                div().flex_none().child(fl!(
                                    "chat-shortcuts-palette-results",
                                    count = found.len()
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }
}
