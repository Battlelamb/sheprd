//! One row of the Overview, read like the phone's agent list: a state rail
//! and the agent's kind disc, the task title with its live status and elapsed
//! time, what the agent last said, then where it runs (repository, worktree,
//! branch, host) with its pull request and CI. Blocked rows show what the
//! agent asks in place of what it said, with direct quick-reply (no modal
//! required). Hovering reveals Reply, Snooze, Settle,
//! Pin, and Open (or Reopen and Forget on a closed agent). Clicking inspects
//! the row in the bottom peek drawer, double-clicking opens it, and Shift or
//! Cmd/Ctrl click selects it for the batch bar.

use super::{
    Key, Marks, Row, State,
    place::{self, Checkout},
    presets,
    view::{Frame, muted_mark, pill, pr_chip, tag},
};
use crate::{
    SheprdWindow,
    config::{corners, mix},
    devices_overview::Look,
    i18n::fl,
    icons::AgentIcon,
};
use gpui::{prelude::*, *};
use sheprd_client::protocol::AgentStatus;
use std::time::SystemTime;

/// How wide a row's state disc is.
pub(super) const DISC: f32 = 20.;
/// Minimum height of a row's title line.
const ROW_HEIGHT: f32 = 26.;
/// Where a row's lines under the title start: past the disc and its gap.
const TEXT_INDENT: f32 = 12. + DISC + 8.;
/// The least a title keeps when the window is narrow.
const TITLE_MIN: f32 = 140.;

/// Where a row is drawn, which decides its actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shelf {
    Active,
    Snoozed(SystemTime),
    Settled,
    /// With the closed agent's id and when it closed.
    Closed(u64, SystemTime),
}

impl SheprdWindow {
    pub(super) fn overview_row(
        &self,
        frame: &Frame,
        row: &Row,
        shelf: Shelf,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = &frame.look;
        let theme = look.theme;
        let selector = match shelf {
            Shelf::Closed(id, _) => format!("overview-closed-{id}"),
            _ => format!("overview-row-{}", row.key.selector()),
        };
        let group = SharedString::from(selector.clone());
        let mark = Marks::of(cx).and_then(|marks| marks.get(&row.key));
        let woke = mark.is_some_and(|mark| mark.woke && shelf == Shelf::Active);
        let pinned = mark.is_some_and(|mark| mark.pinned);
        let menu_open = self.overview.menu.as_ref() == Some(&row.key);
        let selected = shelf == Shelf::Active && self.overview.selection.contains(&row.pick());
        let inspected = !matches!(shelf, Shelf::Closed(..)) && self.overview_inspects(row);
        let blocked = shelf == Shelf::Active && row.state.needs_you();
        let actions = self.overview_actions(row, shelf, pinned, &group, menu_open, look, cx);
        let clicked = row.clone();
        let title_selector = match shelf {
            Shelf::Closed(id, _) => format!("overview-closed-title-{id}"),
            _ => format!("overview-title-{}", row.key.selector()),
        };
        let since = match shelf {
            Shelf::Closed(_, closed) => Some(closed),
            _ => row.since,
        };
        let medium = self.viewport_width >= 760.;
        let status_hint = match shelf {
            Shelf::Snoozed(until) => Some(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(look.small())
                    .text_color(rgb(theme.muted))
                    .child(fl!(
                        "overview-wakes",
                        time = presets::wakes(until, &frame.local)
                    )),
            ),
            _ => Some(
                div()
                    .flex_shrink_0()
                    .max_w(px(260.))
                    .truncate()
                    .text_size(look.small())
                    .text_color(rgb(match row.state {
                        State::Idle => theme.muted,
                        state => look.status(state.status()),
                    }))
                    .child(doing(row)),
            ),
        };

        let inline_prompt = (shelf == Shelf::Active && row.state == State::Blocked)
            .then(|| self.overview_inline_prompt(look, row, window, cx))
            .flatten();

        let blocked_color = look.status(AgentStatus::Blocked);
        let base_bg = if inspected {
            Some(theme.primary_wash())
        } else if selected {
            Some(theme.active)
        } else if blocked {
            Some(mix(theme.background, blocked_color, 7))
        } else {
            None
        };

        let state_color = look.status(row.state.status());
        let main_line = div()
            .relative()
            .min_h(px(ROW_HEIGHT))
            .px_3()
            .pt(px(4.))
            .flex()
            .items_center()
            .gap_2()
            .child(disc(look, row))
            .child(
                div()
                    .debug_selector(move || title_selector.clone())
                    .flex_1()
                    .min_w(px(TITLE_MIN))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.title.clone()),
                    )
                    .when(woke, |title| title.child(tag(look, fl!("overview-woke"))))
                    .when(row.muted, |title| {
                        title.child(muted_mark(row.key.selector(), theme))
                    })
                    .children(status_hint),
            )
            .child(
                look.mono(
                    since
                        .map(|since| presets::elapsed(since, frame.now))
                        .unwrap_or_default(),
                )
                .min_w(px(30.))
                .flex_none()
                .text_right(),
            )
            .child(actions);

        // What the agent last said, under its title.
        let said = row
            .said
            .clone()
            .filter(|_| inline_prompt.is_none())
            .map(|said| {
                let selector = format!("overview-said-{}", row.key.selector());
                div()
                    .debug_selector(move || selector.clone())
                    .pl(px(TEXT_INDENT))
                    .pr_3()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.subtext()))
                    .child(said)
            });

        // Where it runs: repository, worktree, branch, host, pull request.
        let footer = div()
            .pl(px(TEXT_INDENT))
            .pr_3()
            .pb(px(5.))
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .text_size(look.small())
            .child(
                div()
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .child(place_parts(look, row, false)),
            )
            .when(medium && !row.host.is_empty(), |line| {
                line.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(rgb(theme.muted))
                        .child("·")
                        .child(row.host.clone()),
                )
            })
            .when_some(row.pr, |line, pr| line.child(pr_chip(look, pr)));

        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .group(group)
            .flex_none()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(rgb(if blocked {
                mix(theme.background, blocked_color, 26)
            } else {
                mix(theme.background, theme.active, 65)
            }))
            .when_some(base_bg, |row, bg| row.bg(rgb(bg)))
            .relative()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.active)))
            .when(shelf != Shelf::Active, |row| row.opacity(0.7))
            .when(row.state != State::Idle && shelf == Shelf::Active, |line| {
                line.child(
                    div()
                        .absolute()
                        .left(px(2.))
                        .top(px(6.))
                        .bottom(px(6.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(rgb(state_color)),
                )
            })
            .child(main_line)
            .children(said)
            .children(inline_prompt)
            .child(footer)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let modifiers = event.modifiers();
                if shelf == Shelf::Active && (modifiers.shift || modifiers.secondary(cx)) {
                    this.select_overview_row(&clicked, modifiers.shift, cx);
                } else if let Shelf::Closed(id, _) = shelf {
                    this.open_closed_agent(id, window, cx);
                } else if event.click_count() > 1 {
                    this.open_overview_row(&clicked, window, cx);
                } else {
                    this.inspect_overview_row(&clicked, cx);
                }
            }))
            .into_any_element()
    }

    /// What a blocked agent asks, under its row: a chat's question with its
    /// answers, or a terminal's last line with a field queuing a follow-up.
    fn overview_inline_prompt(
        &self,
        look: &Look,
        row: &Row,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if let Some(asks) = self.overview_row_request(look, row, cx) {
            return Some(asks.pl(px(TEXT_INDENT)).pr_3().py(px(2.)));
        }
        let line = self.overview_excerpt(row)?.last()?.clone();
        let theme = look.theme;
        let blocked = look.status(AgentStatus::Blocked);
        let selector = format!("overview-excerpt-{}", row.key.selector());
        let pick = row.pick();
        let pick_selector = pick.selector();
        let can_reply = row.reply_pane().is_some();
        let owner = super::InlineReplyOwner::Row(pick);
        let editing = can_reply && self.overview.inline_reply_owner.as_ref() == Some(&owner);
        let reply_row = row.clone();

        if editing {
            self.overview.inline_reply.update(cx, |input, cx| {
                input.set_appearance(look.ui.clone(), theme.clone(), cx);
            });
        }
        let focused = editing && self.overview.inline_reply.read(cx).focus.is_focused(window);
        let has_text = editing && !self.overview.inline_reply.read(cx).text().trim().is_empty();

        Some(
            div()
                .pl(px(TEXT_INDENT))
                .pr_3()
                .pb(px(2.))
                .pt(px(1.))
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(move || selector.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(look.mono(line).text_color(rgb(blocked)).truncate()),
                )
                .when(editing, |bar| {
                    let send_row = reply_row.clone();
                    let send_id = format!("overview-inline-send-{pick_selector}");
                    let send_sel = send_id.clone();
                    bar.child(
                        div()
                            .id(SharedString::from(format!(
                                "overview-inline-field-{pick_selector}"
                            )))
                            .w(px(210.))
                            .h(px(22.))
                            .px(px(6.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .rounded(px(corners::SMALL))
                            .border_1()
                            .border_color(rgb(if focused {
                                theme.primary()
                            } else {
                                mix(theme.background, blocked, 35)
                            }))
                            .bg(rgb(theme.background))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.overview.inline_reply.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(send_id))
                            .debug_selector(move || send_sel.clone())
                            .h(px(22.))
                            .px_2()
                            .flex_none()
                            .flex()
                            .items_center()
                            .rounded(px(corners::SMALL))
                            .cursor_pointer()
                            .bg(rgb(if has_text {
                                theme.primary()
                            } else {
                                theme.active
                            }))
                            .text_color(rgb(if has_text {
                                theme.text_on(theme.primary())
                            } else {
                                theme.muted
                            }))
                            .text_size(look.small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(fl!("overview-inline-queue"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.submit_inline_overview_reply(&send_row, window, cx);
                            })),
                    )
                })
                .when(can_reply && !editing, |bar| {
                    let trigger_id = format!("overview-inline-trigger-{pick_selector}");
                    let trigger_sel = trigger_id.clone();
                    let trigger_owner = owner.clone();
                    bar.child(
                        div()
                            .id(SharedString::from(trigger_id))
                            .debug_selector(move || trigger_sel.clone())
                            .h(px(22.))
                            .px_2()
                            .flex_none()
                            .flex()
                            .items_center()
                            .rounded(px(corners::SMALL))
                            .border_1()
                            .border_color(rgb(mix(theme.background, blocked, 32)))
                            .bg(rgb(theme.background))
                            .text_size(look.small())
                            .text_color(rgb(theme.muted))
                            .cursor_pointer()
                            .hover(|style| {
                                style
                                    .border_color(rgb(theme.primary()))
                                    .text_color(rgb(theme.foreground))
                            })
                            .child(fl!("overview-inline-when-free"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.focus_inline_overview_reply(trigger_owner.clone(), window, cx);
                            })),
                    )
                }),
        )
    }

    /// A card's status line (also used by Board mode).
    pub(super) fn overview_what(&self, look: &Look, row: &Row, active: bool) -> Div {
        let theme = look.theme;
        let asks = self
            .overview_excerpt(row)
            .filter(|_| active && row.state == State::Blocked)
            .and_then(|lines| lines.last());
        let selector = format!("overview-excerpt-{}", row.key.selector());
        match (asks, row.state) {
            (Some(line), _) => div()
                .debug_selector(move || selector.clone())
                .truncate()
                .text_color(rgb(look.status(AgentStatus::Blocked)))
                .child(line.clone()),
            (None, State::Failed) => div()
                .truncate()
                .text_color(rgb(look.status(AgentStatus::Blocked)))
                .child(row.detail.clone()),
            (None, _) => div()
                .truncate()
                .text_color(rgb(theme.muted))
                .child(doing(row)),
        }
    }

    /// The end of `row`'s pane, when the page holds it.
    pub(super) fn overview_excerpt(&self, row: &Row) -> Option<&Vec<String>> {
        let (endpoint, pane) = row.reply_pane()?;
        self.overview
            .excerpts
            .iter()
            .find(|excerpt| excerpt.endpoint == endpoint && excerpt.pane == pane)
            .map(|excerpt| &excerpt.lines)
    }

    #[allow(clippy::too_many_arguments)]
    fn overview_actions(
        &self,
        row: &Row,
        shelf: Shelf,
        pinned: bool,
        group: &SharedString,
        menu_open: bool,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = look.theme;
        let key = match shelf {
            Shelf::Closed(id, _) => id.to_string(),
            _ => row.key.selector(),
        };
        let action = |name: &'static str, icon: &'static str, label: String| {
            pill(format!("overview-{name}-{key}"), icon, label, look)
        };
        let (snooze, settle, pin, restore, open, reply) = (
            row.key.clone(),
            (row.key.clone(), row.state),
            row.key.clone(),
            row.key.clone(),
            row.clone(),
            row.clone(),
        );
        let mut actions = div()
            .absolute()
            .right(px(8.))
            .top(px(3.))
            .p(px(2.))
            .flex()
            .gap_1()
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.active))
            .when(!menu_open, |actions| {
                actions
                    .opacity(0.)
                    .group_hover(group.clone(), |style| style.opacity(1.))
            });
        if let Shelf::Closed(id, _) = shelf {
            let reopenable = self
                .overview
                .closed
                .get(id)
                .and_then(super::reopen::kind)
                .is_some();
            if reopenable {
                actions = actions.child(
                    action("reopen", "icons/play.svg", fl!("overview-reopen")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.show_activity_panel(
                                crate::sidebar::ActivityPanel::Workspaces,
                                window,
                                cx,
                            );
                            this.activity.return_to = Some(crate::sidebar::ActivityPanel::Overview);
                            this.reopen_closed_agent(id, cx);
                            window.focus(&this.focus, cx);
                        }),
                    ),
                );
            }
            return actions.child(
                action("forget", "icons/close.svg", fl!("overview-forget")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.overview.closed.forget(id);
                        cx.notify();
                    },
                )),
            );
        }
        if shelf == Shelf::Active {
            if row.reply_pane().is_some() {
                actions = actions.child(
                    action("reply", "icons/pencil.svg", fl!("overview-reply")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_overview_reply(vec![reply.clone()], window, cx);
                        }),
                    ),
                );
            }
            actions = actions
                .child(
                    action("snooze", "icons/coffee.svg", fl!("overview-snooze")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.overview.menu = (this.overview.menu.as_ref() != Some(&snooze))
                                .then(|| snooze.clone());
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    action("settle", "icons/check.svg", fl!("overview-settle")).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let (key, state) = &settle;
                            this.mark_overview_row(cx, |marks| marks.settle(key, *state));
                        }),
                    ),
                )
                .child(
                    action(
                        "pin",
                        "icons/lock.svg",
                        if pinned {
                            fl!("overview-unpin")
                        } else {
                            fl!("overview-pin")
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.mark_overview_row(cx, |marks| marks.toggle_pin(&pin));
                    })),
                );
        } else {
            actions = actions.child(restore_action(&key, shelf, restore, look, cx));
        }
        actions = actions.child(
            action("open", "icons/arrow-right.svg", fl!("overview-open")).on_click(cx.listener(
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_overview_row(&open, window, cx);
                },
            )),
        );
        if menu_open {
            actions = actions.child(
                deferred(
                    div()
                        .absolute()
                        .top(px(28.))
                        .right_0()
                        .child(crate::motion::pop_in(
                            self.snooze_menu(vec![(row.key.clone(), row.state)], look, cx),
                            "overview-snooze-menu",
                        )),
                )
                .with_priority(1),
            );
        }
        actions
    }
}

/// Wake now on a snoozed row, Unsettle on a settled one. `id` names the
/// button after the row or the inspector showing it.
pub(super) fn restore_action(
    id: &str,
    shelf: Shelf,
    key: Key,
    look: &Look,
    cx: &mut Context<SheprdWindow>,
) -> Stateful<Div> {
    let label = if shelf == Shelf::Settled {
        fl!("overview-unsettle")
    } else {
        fl!("overview-wake-now")
    };
    pill(
        format!("overview-restore-{id}"),
        "icons/refresh.svg",
        label,
        look,
    )
    .on_click(cx.listener(move |this, _, _, cx| {
        cx.stop_propagation();
        this.mark_overview_row(cx, |marks| marks.release(&key));
    }))
}

/// What a row says its agent is doing: its integration's words, else its
/// name and state, as `pi · blocked`. A failed run's is why it stopped.
pub(super) fn doing(row: &Row) -> String {
    if let Some(doing) = &row.doing {
        return doing.clone();
    }
    if row.state == State::Failed {
        return row.detail.clone();
    }
    let state = crate::sidebar::status_text(row.state.status());
    if row.detail.is_empty() {
        state
    } else {
        fl!(
            "overview-row-doing",
            agent = row.detail.as_str(),
            state = state.as_str()
        )
    }
}

/// The agent's kind in a disc tinted by its state; a failed run's mark is
/// the error sign.
pub(super) fn disc(look: &Look, row: &Row) -> Div {
    let theme = look.theme;
    let color = look.status(row.state.status());
    let icon = match row.state {
        State::Failed => crate::icons::icon("icons/error.svg", 11., color),
        _ => crate::icons::icon(
            AgentIcon::from_identity(row.identity.as_deref()).path(),
            11.,
            theme.foreground,
        ),
    };
    let fill = if row.state == State::Idle { 0 } else { 18 };
    div()
        .size(px(DISC))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(rgb(mix(theme.background, color, 55)))
        .bg(rgb(mix(theme.background, color, fill)))
        .child(icon)
}

/// Where `row`'s agent runs, with or without the host prefix.
pub(super) fn place_parts(look: &Look, row: &Row, host: bool) -> Div {
    let theme = look.theme;
    let separator = || div().flex_none().text_color(rgb(theme.muted)).child("›");
    let mut line = div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_color(rgb(theme.subtext()));
    if host && !row.host.is_empty() {
        line = line.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(crate::icons::icon("icons/computer.svg", 11., theme.muted))
                .child(row.host.clone()),
        );
    }
    let project = row
        .place
        .repository
        .clone()
        .unwrap_or_else(|| row.workspace.clone());
    if !project.is_empty() {
        if host && !row.host.is_empty() {
            line = line.child(separator());
        }
        line = line.child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.foreground))
                .child(project),
        );
    }
    match &row.place.checkout {
        Some(Checkout::Linked(name)) => {
            line = line.child(separator()).child(
                look.mono(name.clone())
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.ink(theme.palette[4]))),
            );
        }
        Some(Checkout::Main) => {
            line = line.child(separator()).child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.muted))
                    .child(fl!("overview-main-checkout")),
            );
        }
        None => {}
    }
    let branch = row
        .branch
        .as_deref()
        .filter(|branch| !branch.is_empty())
        .filter(|branch| {
            row.place
                .worktree()
                .is_none_or(|worktree| !place::repeats(branch, worktree))
        });
    if let Some(branch) = branch {
        line = line
            .child(separator())
            .child(look.mono(branch.to_owned()).min_w_0().truncate());
    }
    line
}
