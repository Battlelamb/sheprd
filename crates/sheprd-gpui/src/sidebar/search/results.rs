//! Drawing the grouped results that replace the spaces list while the search
//! holds a query.

use super::{Hit, Kind};
use crate::{
    SheprdWindow,
    config::{Theme, corners, mix},
    i18n::fl,
    sidebar::{
        agents::{Indicators, status_indicator},
        label_text,
        layout::SidebarLook,
        line_height, scaled,
    },
};
use gpui::{prelude::*, *};

impl SheprdWindow {
    /// The results for `hits`, grouped under a heading per kind.
    pub(in crate::sidebar) fn sidebar_search_results(
        &self,
        hits: Vec<Hit>,
        indicators: Indicators,
        look: SidebarLook,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let font = &self.config.sidebar;
        let content_x = look.content_x();
        let mut list = div()
            .id("sidebar-search-results")
            .debug_selector(|| "sidebar-search-results".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_search.scroll);
        let traces_loading = self.sidebar_search.traces.is_loading();
        let show_traces_loading = self.sidebar_search.traces.show_loading();
        let traces_failed = self.sidebar_search.traces.is_failed();
        if hits.is_empty() {
            let empty_text = if traces_loading {
                fl!("sidebar-search-traces-searching")
            } else if traces_failed {
                fl!("sidebar-search-traces-failed")
            } else {
                fl!("sidebar-search-no-matches")
            };
            return list
                .child(
                    div()
                        .px(px(content_x))
                        .text_color(rgb(theme.muted))
                        .truncate()
                        .child(label_text(&empty_text)),
                )
                .when(!traces_loading && self.can_ask_agent(), |list| {
                    list.child(self.ask_agent_row(look, cx))
                });
        }
        let selected = self.sidebar_search.selected.min(hits.len() - 1);
        let mut section = None;
        for (index, hit) in hits.into_iter().enumerate() {
            if section != Some(hit.kind) {
                section = Some(hit.kind);
                list = list.child(
                    div()
                        .px(px(content_x))
                        .pt(px(if index == 0 { 0. } else { 8. }))
                        .pb(px(2.))
                        .text_size(px((font.size * 0.85).round()))
                        .text_color(rgb(theme.muted))
                        .child(label_text(&match hit.kind {
                            Kind::Device => fl!("sidebar-search-devices"),
                            Kind::Worktree => fl!("sidebar-search-worktrees"),
                            Kind::Branch => fl!("sidebar-search-branches"),
                            Kind::PullRequest => fl!("sidebar-search-pull-requests"),
                            Kind::Note => fl!("sidebar-search-notes"),
                            Kind::Session => fl!("sidebar-search-sessions"),
                            Kind::Trace => fl!("sidebar-search-traces"),
                        })),
                );
            }
            let lead = match (hit.kind, hit.status) {
                (Kind::Worktree | Kind::Session, Some(status)) => {
                    status_indicator(status, font, indicators).into_any_element()
                }
                (kind, _) => svg()
                    .path(match kind {
                        Kind::Device => "icons/devices.svg",
                        Kind::Note => "icons/note.svg",
                        Kind::PullRequest => "icons/pull-request.svg",
                        Kind::Worktree | Kind::Branch => "icons/git-branch.svg",
                        Kind::Session | Kind::Trace => "icons/sessions.svg",
                    })
                    .size(px(indicators.width(font).max(scaled(font, 12.))))
                    .flex_none()
                    .text_color(rgb(theme.subtext()))
                    .into_any_element(),
            };
            let target = hit.target.clone();
            let hover = mix(theme.sidebar_background(), theme.active, 60);
            list = list.child(
                div()
                    .id(("sidebar-search-hit", index))
                    .debug_selector(move || format!("sidebar-search-hit-{index}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(look.density.gap()))
                    .mx(px(4.))
                    .px(px((content_x - 4.).max(0.)))
                    .py(px(2.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .when(index == selected, |row| row.bg(rgb(theme.active)))
                    .when(index != selected, |row| {
                        row.hover(move |style| style.bg(rgb(hover)))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_search_hit(&target, window, cx);
                    }))
                    .child(lead)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(line_height(font)))
                                    .truncate()
                                    .child(marked(&hit, theme)),
                            )
                            .child(
                                div()
                                    .h(px(line_height(font)))
                                    .truncate()
                                    .text_color(rgb(theme.muted))
                                    .child(label_text(&hit.context)),
                            ),
                    ),
            );
        }
        if show_traces_loading {
            list = list.child(
                div()
                    .px(px(content_x))
                    .pt(px(8.))
                    .text_size(px((font.size * 0.85).round()))
                    .text_color(rgb(theme.muted))
                    .truncate()
                    .child(label_text(&fl!("sidebar-search-traces-searching"))),
            );
        } else if traces_failed {
            list = list.child(
                div()
                    .px(px(content_x))
                    .pt(px(8.))
                    .text_size(px((font.size * 0.85).round()))
                    .text_color(rgb(theme.muted))
                    .truncate()
                    .child(label_text(&fl!("sidebar-search-traces-failed"))),
            );
        }
        list
    }
}

impl SheprdWindow {
    /// The one thing left to do when nothing matched, which Enter does too.
    fn ask_agent_row(&self, look: SidebarLook, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = &self.theme;
        let font = &self.config.sidebar;
        let content_x = look.content_x();
        div()
            .id("sidebar-search-ask")
            .debug_selector(|| "sidebar-search-ask".into())
            .role(Role::Button)
            .aria_label(fl!("finder-ask"))
            .flex_none()
            .flex()
            .items_start()
            .gap(px(look.density.gap()))
            .mt(px(6.))
            .mx(px(4.))
            .px(px((content_x - 4.).max(0.)))
            .py(px(4.))
            .rounded(px(corners::SMALL))
            .cursor_pointer()
            .bg(rgb(theme.active))
            .on_click(cx.listener(|this, _, window, cx| this.ask_agent_from_sidebar(window, cx)))
            .child(
                div().h(px(line_height(font))).flex().items_center().child(
                    svg()
                        .path("icons/sparkles.svg")
                        .size(px(scaled(font, 12.)))
                        .flex_none()
                        .text_color(rgb(theme.subtext())),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(label_text(&fl!("finder-ask")))
                    .child(
                        div()
                            .text_color(rgb(theme.muted))
                            .child(label_text(&fl!("finder-ask-hint"))),
                    ),
            )
    }
}

/// The result's text with its matching part picked out in the accent wash.
fn marked(hit: &Hit, theme: &Theme) -> StyledText {
    let styled = StyledText::new(hit.text.clone());
    if hit.range.is_empty() {
        return styled;
    }
    let wash = theme.primary_wash();
    styled.with_highlights([(
        hit.range.clone(),
        HighlightStyle {
            color: Some(rgb(theme.text_on(wash)).into()),
            background_color: Some(rgb(wash).into()),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        },
    )])
}
