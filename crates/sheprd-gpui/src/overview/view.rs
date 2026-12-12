//! The Overview page as drawn: a single 38px command bar (clickable status
//! filter pills, search field, Status/Repo/Host grouping, List/Board switch,
//! and Clear all), a 28px top Fleet Strip for hosts, the compact triage table
//! (`row`) or board (`board`), and the slim bottom Peek Drawer (`inspector`).

use super::{
    Key, Row, Sections, State,
    filter::{GroupBy, StatusFilter},
    presets,
    row::Shelf,
};
use crate::{
    SheprdWindow,
    config::{corners, mix},
    devices_overview::Look,
    fonts::StyledFont,
    i18n::fl,
    pull_request::Outcome,
};
use chrono::{DateTime, Local};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;
use std::time::SystemTime;

/// How tall a [`pill`] is.
const PILL_HEIGHT: f32 = 22.;

/// What every row of one frame draws with.
pub(super) struct Frame<'a> {
    pub(super) look: Look<'a>,
    pub(super) now: SystemTime,
    pub(super) local: DateTime<Local>,
}

impl SheprdWindow {
    /// The page across the window's body.
    pub(crate) fn render_overview(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame {
            look: self.overview_look(cx),
            now: SystemTime::now(),
            local: Local::now(),
        };
        let every = self.overview_sections(cx);
        let base = self.overview_base_sections(cx);
        let sections = self.overview_page_sections(cx);
        let theme = frame.look.theme;
        let nothing = every.is_empty()
            && self.overview.closed.is_empty()
            && self.overview_alerts().is_empty();
        let list = if nothing {
            overview_empty(&frame.look)
        } else if self.overview.board {
            self.overview_board(&frame, &sections, cx)
        } else {
            self.overview_list(&frame, &sections, window, cx)
        };
        let peek = self.render_overview_inspector(&frame, &sections, window, cx);

        div()
            .id("overview")
            .debug_selector(|| "overview".into())
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.foreground))
            .text_font(frame.look.ui)
            .text_size(px(frame.look.ui.size))
            .child(self.overview_summary(&frame.look, &base, window, cx))
            .child(self.render_overview_hosts(&frame.look, &every, cx))
            .children(self.render_overview_runs(&frame.look, frame.now, cx))
            .children(self.overview_batch(&frame.look, &sections, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("overview-list")
                            .debug_selector(|| "overview-list".into())
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.overview.scroll)
                            .child(list),
                    )
                    .children(peek),
            )
            .into_any_element()
    }

    /// Single 38px command bar: title, clickable status filter pills, inline
    /// search, Group-by segmented switch, List/Board switch, and Clear all.
    fn overview_summary(
        &self,
        look: &Look,
        base: &Sections,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        self.overview.search.update(cx, |input, cx| {
            input.set_appearance(look.ui.clone(), theme.clone(), cx);
        });
        let search_focused = self.overview.search.read(cx).focus.is_focused(window);
        let typed = !self.overview.search_words.is_empty();
        let active_filter = self.overview.status_filter;
        let all_count = base.active_count();
        let needs_count = base.count_status(StatusFilter::Needs);
        let ready_count = base.count_status(StatusFilter::Ready);
        let working_count = base.count_status(StatusFilter::Working);
        let idle_count = base.count_status(StatusFilter::Idle);

        let filter_pill = |id: &'static str,
                           filter: StatusFilter,
                           label: String,
                           count: usize,
                           dot: Option<AgentStatus>,
                           urgent: bool| {
            let on = active_filter == filter;
            let blocked = look.status(AgentStatus::Blocked);
            let show = filter == StatusFilter::All || count > 0 || on;
            show.then(|| {
                let (bg, border, fg) = if on {
                    (theme.active, theme.active, theme.foreground)
                } else if urgent {
                    (
                        mix(theme.background, blocked, 10),
                        mix(theme.background, blocked, 34),
                        blocked,
                    )
                } else {
                    (theme.background, theme.background, theme.subtext())
                };
                div()
                    .id(id)
                    .debug_selector(move || id.into())
                    .h(px(PILL_HEIGHT))
                    .px(px(7.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(corners::SMALL))
                    .border_1()
                    .border_color(rgb(border))
                    .bg(rgb(bg))
                    .text_size(look.small())
                    .text_color(rgb(fg))
                    .when(on || urgent, |pill| pill.font_weight(FontWeight::SEMIBOLD))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
                    .when_some(dot, |pill, status| pill.child(look.dot(status)))
                    .child(label)
                    .child(look.mono(count.to_string()).text_color(rgb(if on {
                        theme.foreground
                    } else if urgent {
                        blocked
                    } else {
                        theme.muted
                    })))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose_overview_status(filter, cx);
                    }))
            })
        };

        let search_field = div()
            .id("overview-search")
            .debug_selector(|| "overview-search".into())
            .w(px(if self.viewport_width < 920. {
                130.
            } else {
                175.
            }))
            .h(px(PILL_HEIGHT))
            .px(px(7.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .rounded(px(corners::SMALL))
            .border_1()
            .border_color(rgb(if search_focused {
                theme.primary()
            } else {
                theme.active
            }))
            .bg(rgb(if search_focused {
                theme.background
            } else {
                theme.surface
            }))
            .child(div().flex_1().min_w_0().child(self.overview.search.clone()))
            .when(typed, |field| {
                field.child(
                    div()
                        .id("overview-search-clear")
                        .debug_selector(|| "overview-search-clear".into())
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(corners::SMALL))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.active)))
                        .child(crate::icons::icon("icons/close.svg", 10., theme.muted))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let input = this.overview.search.clone();
                            input.update(cx, |input, cx| input.clear(cx));
                            window.focus(&input.read(cx).focus.clone(), cx);
                        })),
                )
            });

        div()
            .debug_selector(|| "overview-summary".into())
            .flex_none()
            .px_3()
            .py(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(rgb(theme.active))
            .child(
                div()
                    .min_h(px(PILL_HEIGHT))
                    .pr_1()
                    .flex()
                    .items_center()
                    .text_size(px(look.ui.size + 2.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("overview-title")),
            )
            .children(filter_pill(
                "overview-filter-all",
                StatusFilter::All,
                fl!("overview-filter-all"),
                all_count,
                None,
                false,
            ))
            .children(filter_pill(
                "overview-filter-needs",
                StatusFilter::Needs,
                fl!("overview-needs-you"),
                needs_count,
                Some(AgentStatus::Blocked),
                needs_count > 0,
            ))
            .children(filter_pill(
                "overview-filter-ready",
                StatusFilter::Ready,
                fl!("overview-ready-for-review"),
                ready_count,
                Some(AgentStatus::Done),
                false,
            ))
            .children(filter_pill(
                "overview-filter-working",
                StatusFilter::Working,
                fl!("overview-working"),
                working_count,
                Some(AgentStatus::Working),
                false,
            ))
            .children(filter_pill(
                "overview-filter-idle",
                StatusFilter::Idle,
                fl!("overview-idle"),
                idle_count,
                Some(AgentStatus::Idle),
                false,
            ))
            .child(div().flex_1().min_w(px(8.)))
            .child(search_field)
            .when(!self.overview.board, |bar| {
                bar.child(self.overview_group_switch(look, cx))
            })
            .child(self.overview_mode_switch(look, cx))
            .children(self.overview_clear_all(look, cx))
    }

    /// Segmented switch between Status, Repo, and Host grouping in List mode.
    fn overview_group_switch(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let theme = look.theme;
        let option = |id: &'static str, label: String, group: GroupBy| {
            let on = self.overview.group_by == group;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(PILL_HEIGHT))
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(look.small())
                .child(label)
                .when(on, |item| {
                    item.bg(rgb(theme.active))
                        .text_color(rgb(theme.foreground))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |item| {
                    item.text_color(rgb(theme.subtext()))
                        .hover(|style| style.bg(rgb(theme.active)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose_overview_group(group, cx);
                }))
        };
        div()
            .flex()
            .flex_none()
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .overflow_hidden()
            .child(option(
                "overview-group-status",
                fl!("overview-group-status"),
                GroupBy::Status,
            ))
            .child(option(
                "overview-group-repo",
                fl!("overview-group-repo"),
                GroupBy::Repo,
            ))
            .child(option(
                "overview-group-host",
                fl!("overview-group-host"),
                GroupBy::Host,
            ))
    }

    /// The switch between the list and the board.
    fn overview_mode_switch(&self, look: &Look, cx: &mut Context<Self>) -> Div {
        let theme = look.theme;
        let mode = |id: &'static str, label: String, board: bool| {
            let on = self.overview.board == board;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(PILL_HEIGHT))
                .px_2()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(look.small())
                .child(label)
                .when(on, |mode| {
                    mode.bg(rgb(theme.active))
                        .text_color(rgb(theme.foreground))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!on, |mode| {
                    mode.text_color(rgb(theme.subtext()))
                        .hover(|style| style.bg(rgb(theme.active)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.overview.board = board;
                    this.prune_overview_focus(cx);
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_none()
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .overflow_hidden()
            .child(mode("overview-mode-list", fl!("overview-mode-list"), false))
            .child(mode(
                "overview-mode-board",
                fl!("overview-mode-board"),
                true,
            ))
    }

    fn overview_list(
        &self,
        frame: &Frame,
        sections: &Sections,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = &frame.look;
        let theme = look.theme;
        let row = |row: &Row, shelf: Shelf, cx: &mut Context<Self>| {
            let drawn = self.overview_row(frame, row, shelf, window, cx);
            match self.overview_row_notes(look, row, cx) {
                Some(notes) => div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(drawn)
                    .child(notes)
                    .into_any_element(),
                None => drawn,
            }
        };
        let mut list = div().pb_3().flex().flex_col();

        if sections.active_count() == 0 && self.overview_narrowed() {
            list = list.child(
                div()
                    .debug_selector(|| "overview-no-matches".into())
                    .py_6()
                    .px_4()
                    .text_center()
                    .text_color(rgb(theme.muted))
                    .child(fl!("overview-no-matches")),
            );
        } else {
            match self.overview.group_by {
                GroupBy::Status => {
                    if !sections.pinned.is_empty() {
                        list = list.child(heading(
                            look,
                            fl!("overview-pinned"),
                            Some(sections.pinned.len()),
                        ));
                        for pinned in &sections.pinned {
                            list = list.child(row(pinned, Shelf::Active, cx));
                        }
                    }
                    let mut needs = div()
                        .debug_selector(|| "overview-needs".into())
                        .flex()
                        .flex_col()
                        .child(status_heading(
                            look,
                            fl!("overview-needs-you"),
                            sections.needs.len(),
                            AgentStatus::Blocked,
                        ));
                    for waiting in &sections.needs {
                        needs = needs.child(row(waiting, Shelf::Active, cx));
                    }
                    if !sections.needs.is_empty() {
                        list = list.child(needs);
                    }
                    if !sections.ready.is_empty() {
                        list = list.child(status_heading(
                            look,
                            fl!("overview-ready-for-review"),
                            sections.ready.len(),
                            AgentStatus::Done,
                        ));
                    }
                    for ready in &sections.ready {
                        list = list.child(row(ready, Shelf::Active, cx));
                    }
                    if !sections.working.is_empty() {
                        list = list.child(status_heading(
                            look,
                            fl!("overview-working"),
                            sections.working.len(),
                            AgentStatus::Working,
                        ));
                    }
                    for working in &sections.working {
                        list = list.child(row(working, Shelf::Active, cx));
                    }
                    if !sections.idle.is_empty() || !sections.long_idle.is_empty() {
                        list = list.child(status_heading(
                            look,
                            fl!("overview-idle"),
                            sections.idle.len() + sections.long_idle.len(),
                            AgentStatus::Idle,
                        ));
                        for idle in &sections.idle {
                            list = list.child(row(idle, Shelf::Active, cx));
                        }
                    }
                    if !sections.long_idle.is_empty() {
                        list = list.child(self.overview_shelf(
                            look,
                            ShelfId::LongIdle,
                            sections.long_idle.len(),
                            cx,
                        ));
                    }
                    if self.overview.idle_open {
                        for idle in &sections.long_idle {
                            list = list.child(row(idle, Shelf::Active, cx));
                        }
                    }
                }
                GroupBy::Repo | GroupBy::Host => {
                    for (label, rows) in
                        sections.grouped_active(self.overview.group_by, self.overview.idle_open)
                    {
                        list = list.child(heading(look, label, Some(rows.len())));
                        for grouped in rows {
                            list = list.child(row(grouped, Shelf::Active, cx));
                        }
                    }
                    if !sections.long_idle.is_empty() && !self.overview.idle_open {
                        list = list.child(self.overview_shelf(
                            look,
                            ShelfId::LongIdle,
                            sections.long_idle.len(),
                            cx,
                        ));
                    }
                }
            }
        }

        let closed = self.overview.closed.len();
        let alerts = self.overview_alerts();
        if sections.snoozed.is_empty()
            && sections.settled.is_empty()
            && closed == 0
            && alerts.is_empty()
        {
            return list;
        }
        list = list.child(div().mt_2().h(px(1.)).bg(rgb(theme.active)));
        if !sections.snoozed.is_empty() {
            list =
                list.child(self.overview_shelf(look, ShelfId::Snoozed, sections.snoozed.len(), cx));
        }
        if self.overview.snoozed_open {
            for (snoozed, until) in &sections.snoozed {
                list = list.child(row(snoozed, Shelf::Snoozed(*until), cx));
            }
        }
        if !sections.settled.is_empty() {
            list =
                list.child(self.overview_shelf(look, ShelfId::Settled, sections.settled.len(), cx));
        }
        if self.overview.settled_open {
            for settled in &sections.settled {
                list = list.child(row(settled, Shelf::Settled, cx));
            }
        }
        if closed > 0 {
            list = list.child(self.overview_shelf(look, ShelfId::Closed, closed, cx));
        }
        if self.overview.closed_open {
            for agent in self.overview.closed.agents() {
                list = list.child(row(&agent.row, Shelf::Closed(agent.id, agent.closed), cx));
            }
        }
        if !alerts.is_empty() {
            list = list.child(self.overview_shelf(look, ShelfId::Alerts, alerts.len(), cx));
        }
        if self.overview.alerts_open {
            for alert in alerts {
                list = list.child(self.overview_alert(frame, alert, cx));
            }
        }
        list
    }

    fn overview_shelf(
        &self,
        look: &Look,
        shelf: ShelfId,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = look.theme;
        let (id, label, open) = match shelf {
            ShelfId::Snoozed => (
                "overview-snoozed",
                fl!("overview-snoozed"),
                self.overview.snoozed_open,
            ),
            ShelfId::Settled => (
                "overview-settled",
                fl!("overview-settled"),
                self.overview.settled_open,
            ),
            ShelfId::Closed => (
                "overview-closed",
                fl!("overview-closed"),
                self.overview.closed_open,
            ),
            ShelfId::Alerts => (
                "overview-alerts",
                fl!("overview-alerts"),
                self.overview.alerts_open,
            ),
            ShelfId::LongIdle => (
                "overview-long-idle",
                fl!("overview-long-idle", count = count),
                self.overview.idle_open,
            ),
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .mt_1()
            .h(px(26.))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .text_size(look.small())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme.muted))
            .child(
                svg()
                    .path(if open {
                        "icons/chevron-down.svg"
                    } else {
                        "icons/chevron-right.svg"
                    })
                    .size(px(11.))
                    .text_color(rgb(theme.muted)),
            )
            .child(label)
            .when(!matches!(shelf, ShelfId::LongIdle), |row| {
                row.child(count.to_string())
            })
            .when(matches!(shelf, ShelfId::Alerts), |row| {
                row.child(div().flex_1())
                    .child(self.overview_alerts_clear(look, cx))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let open = match shelf {
                    ShelfId::Snoozed => &mut this.overview.snoozed_open,
                    ShelfId::Settled => &mut this.overview.settled_open,
                    ShelfId::Closed => &mut this.overview.closed_open,
                    ShelfId::Alerts => &mut this.overview.alerts_open,
                    ShelfId::LongIdle => &mut this.overview.idle_open,
                };
                *open = !*open;
                cx.notify();
            }))
    }

    /// The times `targets` can be snoozed until.
    pub(super) fn snooze_menu(
        &self,
        targets: Vec<(Key, State)>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let mut menu = div()
            .debug_selector(|| "overview-snooze-menu".into())
            .occlude()
            .w(px(230.))
            .p_1()
            .flex()
            .flex_col()
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .shadow_lg()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_size(look.small())
                    .text_color(rgb(theme.muted))
                    .child(fl!("overview-snooze-until")),
            );
        for (index, preset) in presets::presets(&Local::now()).into_iter().enumerate() {
            let (targets, until) = (targets.clone(), preset.until);
            menu = menu.child(
                div()
                    .id(("overview-snooze-preset", index))
                    .debug_selector(move || format!("overview-snooze-preset-{index}"))
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(corners::CONTROL))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.active)))
                    .child(
                        div()
                            .flex_1()
                            .child(crate::i18n::message(preset.label, &[])),
                    )
                    .child(look.mono(preset.when))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.overview.batch_menu {
                            this.overview.selection.clear();
                        }
                        this.mark_overview_row(cx, |marks| {
                            targets.iter().fold(false, |changed, (key, state)| {
                                marks.snooze(key, *state, until) | changed
                            })
                        });
                    })),
            );
        }
        menu
    }
}

/// The shelves under the list, which fold.
#[derive(Clone, Copy)]
enum ShelfId {
    Snoozed,
    Settled,
    Closed,
    /// Recent alerts, newest first.
    Alerts,
    /// Agents idle long enough to fold, as the one "+N idle" row.
    LongIdle,
}

/// What the page is for, while it has nothing to list.
fn overview_empty(look: &Look) -> Div {
    let theme = look.theme;
    div()
        .debug_selector(|| "overview-empty".into())
        .size_full()
        .min_h(px(320.))
        .px_6()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(
            svg()
                .path("icons/computer.svg")
                .size(px(22.))
                .text_color(rgb(theme.muted)),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(fl!("overview-empty-title")),
        )
        .child(
            div()
                .max_w(px(460.))
                .text_center()
                .text_color(rgb(theme.muted))
                .child(fl!("overview-empty")),
        )
}

/// A small labelled button, as rows and the batch bar offer their actions.
pub(super) fn pill(id: String, icon: &'static str, label: String, look: &Look) -> Stateful<Div> {
    let theme = look.theme;
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .h(px(PILL_HEIGHT))
        .px(px(6.))
        .flex()
        .items_center()
        .gap_1()
        .rounded(px(corners::SMALL))
        .border_1()
        .border_color(rgb(theme.active))
        .bg(rgb(theme.background))
        .cursor_pointer()
        .text_size(look.small())
        .child(
            svg()
                .path(icon)
                .size(px(11.))
                .flex_none()
                .text_color(rgb(theme.subtext())),
        )
        .child(label)
}

/// Compact 24px section heading with status dot and count.
fn status_heading(look: &Look, label: String, count: usize, status: AgentStatus) -> Div {
    let theme = look.theme;
    div()
        .h(px(24.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.active))
        .text_size(look.small())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.subtext()))
        .child(look.dot(status))
        .child(label)
        .child(look.mono(count.to_string()))
}

fn heading(look: &Look, label: String, count: Option<usize>) -> Div {
    let theme = look.theme;
    div()
        .h(px(24.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.active))
        .text_size(look.small())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(theme.subtext()))
        .child(label)
        .when_some(count, |heading, count| {
            heading.child(look.mono(count.to_string()))
        })
}

/// The struck-through bell after a muted agent's title. The rows carry no
/// accessible name of their own, so the mark names itself.
pub(super) fn muted_mark(key: String, theme: &crate::config::Theme) -> Stateful<Div> {
    let selector = format!("overview-muted-{key}");
    crate::icons::spoken_muted(
        SharedString::from(selector.clone()),
        crate::icons::icon(crate::icons::MUTED, 12., theme.subtext()),
    )
    .debug_selector(move || selector.clone())
}

pub(super) fn tag(look: &Look, text: String) -> Div {
    let theme = look.theme;
    let color = look.status(AgentStatus::Done);
    div()
        .flex_none()
        .px(px(6.))
        .rounded_full()
        .bg(rgb(mix(theme.background, color, 18)))
        .text_color(rgb(color))
        .text_size(look.small())
        .child(text)
}

pub(super) fn pr_chip(look: &Look, pr: super::model::Pr) -> Div {
    let theme = look.theme;
    // The checks' outcome, said in a mark as well as a color.
    let checks = match pr.checks {
        Some(Outcome::Failed) => Some(("✕", look.status(AgentStatus::Blocked))),
        Some(Outcome::Pending) => Some(("◌", look.status(AgentStatus::Working))),
        Some(Outcome::Passed) => Some(("✓", theme.ink(theme.palette[2]))),
        Some(Outcome::Skipped) | None => None,
    };
    let border = checks.map_or(theme.active, |(_, color)| mix(theme.background, color, 40));
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(4.))
        .px(px(5.))
        .rounded(px(corners::SMALL))
        .border_1()
        .border_color(rgb(border))
        .when_some(checks, |chip, (_, color)| {
            chip.bg(rgb(mix(theme.background, color, 8)))
        })
        .child(
            svg()
                .path("icons/pull-request.svg")
                .size(px(11.))
                .flex_none()
                .text_color(rgb(theme.muted)),
        )
        .child(look.mono(format!("#{}", pr.number)))
        .when_some(checks, |chip, (mark, color)| {
            chip.child(look.mono(mark).text_color(rgb(color)))
        })
}
