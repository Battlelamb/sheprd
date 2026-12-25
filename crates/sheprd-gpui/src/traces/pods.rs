//! Live pod view. Merge the rosters already received over attached chat
//! connections. Only an actual reporting chat supplies a navigation target.
use super::*;
use crate::{
    config::corners, fonts::StyledFont, notifications::safe_text, orchestrator::Look,
    sidebar::AgentTarget,
};
use sheprd_chat_protocol::{
    EndpointId, RailCheckItem, RailComponent, RailPanel, RailTone, rail::POD_PANEL,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

const MAX_GROUPS: usize = 100;

#[derive(Default)]
pub(super) struct Board {
    pub(super) visible: bool,
    filter: FilterBy,
    folded: BTreeSet<String>,
    groups: BTreeMap<String, Roster>,
    next: Option<Instant>,
    scroll: ScrollHandle,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum FilterBy {
    #[default]
    All,
    Overlap,
    Checkout,
}

#[derive(Clone, PartialEq, Eq)]
struct Destination {
    host: String,
    label: String,
    target: AgentTarget,
    endpoint: EndpointId,
    pane: String,
    title: Option<String>,
}

#[derive(PartialEq, Eq)]
struct Row {
    item: RailCheckItem,
    chat: Option<Destination>,
}

#[derive(PartialEq, Eq)]
struct Roster {
    title: String,
    scope: RailTone,
    members: BTreeMap<String, Row>,
}

impl Roster {
    fn matches(&self, filter: FilterBy) -> bool {
        match filter {
            FilterBy::All => true,
            FilterBy::Overlap => self.scope != RailTone::Muted,
            FilterBy::Checkout => self.scope == RailTone::Muted,
        }
    }
}

fn collect(groups: &mut BTreeMap<String, Roster>, panel: &RailPanel, destination: &Destination) {
    if panel.id != POD_PANEL {
        return;
    }
    for component in panel.body.iter().take(6) {
        let RailComponent::Group {
            id: Some(id),
            title,
            badge: Some(scope),
            items,
            ..
        } = component
        else {
            continue;
        };
        if uuid::Uuid::parse_str(id).is_err()
            || items.len() < 2
            || (!groups.contains_key(id) && groups.len() >= MAX_GROUPS)
        {
            continue;
        }
        let group = groups.entry(id.clone()).or_insert_with(|| Roster {
            title: safe_text(title, 160),
            scope: scope.tone,
            members: BTreeMap::new(),
        });
        for (index, item) in items.iter().take(8).enumerate() {
            // A report from the member itself supersedes any peer copy.
            if index == 0 || !group.members.contains_key(&item.id) {
                group.members.insert(
                    item.id.clone(),
                    Row {
                        item: item.clone(),
                        chat: (index == 0).then(|| destination.clone()),
                    },
                );
            }
        }
    }
}

impl SheprdWindow {
    pub(crate) fn open_pods(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.config.features.virtual_pods || !self.activity_bar_leads() {
            return;
        }
        self.ensure_traces_page(cx);
        if let Some(page) = self.traces.page.as_mut() {
            page.pods.visible = true;
            page.pods.next = None;
            page.pods.filter = FilterBy::All;
            page.pods.scroll.set_offset(Point::default());
        }
        self.show_activity_panel(ActivityPanel::Traces, window, cx);
        self.refresh_pods(cx);
    }

    pub(super) fn refresh_pods(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if !self
            .traces
            .page
            .as_ref()
            .is_some_and(|p| p.pods.visible && p.pods.next.is_none_or(|next| next <= now))
        {
            return;
        }
        let mut groups = BTreeMap::new();
        for (index, agent) in self.panel_agents() {
            let Some(chat) = self
                .listed_chat_pane(index, &agent)
                .filter(|c| c.attached())
            else {
                continue;
            };
            let Some(panel) = chat
                .session
                .transcript()
                .rail_panels
                .iter()
                .find(|p| p.id == POD_PANEL)
            else {
                continue;
            };
            let Some(host) = self.endpoints.get(index) else {
                continue;
            };
            let dest = Destination {
                host: host.id.clone(),
                label: safe_text(&host.label, 100),
                target: agent.target(),
                endpoint: chat.target.endpoint.clone(),
                pane: chat.target.pane_id.clone(),
                title: self
                    .listed_pane_name(&agent, cx)
                    .or_else(|| agent.place().map(|(place, _)| place.to_owned()))
                    .map(|t| safe_text(&t, 120)),
            };
            collect(&mut groups, panel, &dest);
        }
        if let Some(page) = &mut self.traces.page {
            let board = &mut page.pods;
            board.next = Some(now + Duration::from_secs(1));
            if board.groups != groups {
                board.folded.retain(|key| groups.contains_key(key));
                board.groups = groups;
                cx.notify();
            }
        }
    }

    fn visit_pod_chat(&mut self, dest: &Destination, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .chats
            .pane(&dest.pane)
            .is_some_and(|chat| chat.attached() && chat.target.endpoint == dest.endpoint)
        {
            self.show_flash(
                crate::window::Flash::warning(fl!("traces-pods-chat-gone")),
                cx,
            );
            return;
        }
        self.show_activity_panel(ActivityPanel::Workspaces, window, cx);
        self.open_listed_agent(&dest.host, &dest.target, window, cx);
    }

    pub(super) fn pods_view(
        &self,
        look: &Look,
        board: &Board,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = &look.theme;
        let filters = [
            (FilterBy::All, fl!("traces-pods-all")),
            (FilterBy::Overlap, fl!("traces-pods-overlap")),
            (FilterBy::Checkout, fl!("traces-pods-checkouts")),
        ];
        let controls =
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(filters.into_iter().enumerate().map(|(i, (filter, label))| {
                    let count = board.groups.values().filter(|g| g.matches(filter)).count();
                    look.pill(format!("pods-filter-{i}"), board.filter == filter)
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .child(label)
                        .child(count.to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(page) = &mut this.traces.page {
                                page.pods.filter = filter;
                                page.pods.scroll.set_offset(Point::default());
                                cx.notify();
                            }
                        }))
                }));
        let mut shown: Vec<_> = board
            .groups
            .iter()
            .filter(|(_, g)| g.matches(board.filter))
            .collect();
        shown.sort_by_key(|(_, g)| {
            (
                g.scope == RailTone::Muted,
                g.scope != RailTone::Warning,
                &g.title,
            )
        });
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div().flex().items_center().gap_3().child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(look.ui.size + 7.))
                        .child(fl!("traces-pods-title")),
                ),
            )
            .child(
                look.compact_button("pods-sessions", fl!("traces-pods-sessions"))
                    .debug_selector(|| "pods-sessions".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(page) = &mut this.traces.page {
                            page.pods.visible = false;
                            cx.notify();
                        }
                    })),
            );
        let empty = if board.groups.is_empty() {
            fl!("traces-pods-empty")
        } else {
            fl!("traces-pods-filter-empty")
        };
        div()
            .id("pods-section")
            .debug_selector(|| "pods-section".into())
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .text_font(&look.ui)
            .text_size(look.size())
            .text_color(rgb(theme.foreground))
            .bg(rgb(theme.background))
            .child(header)
            .child(
                look.muted(fl!("traces-pods-subtitle"))
                    .text_color(rgb(theme.subtext())),
            )
            .child(controls)
            .child(
                div()
                    .id("pods-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&board.scroll)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .when(shown.is_empty(), |body| {
                                body.child(
                                    div()
                                        .debug_selector(|| "pods-empty".into())
                                        .p_4()
                                        .bg(rgb(theme.surface))
                                        .rounded(px(corners::SMALL))
                                        .child(empty),
                                )
                            })
                            .children(shown.into_iter().map(|(id, g)| {
                                self.pod_card(look, id, g, board.folded.contains(id), cx)
                            }))
                            .child(look.muted(fl!("traces-pods-footnote"))),
                    ),
            )
            .into_any_element()
    }

    fn pod_card(
        &self,
        look: &Look,
        id: &str,
        group: &Roster,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &look.theme;
        let (tone, scope) = match group.scope {
            RailTone::Warning => (look.hue(3), fl!("traces-pods-symbol")),
            RailTone::Muted => (theme.subtext(), fl!("traces-pods-worktree")),
            _ => (look.hue(4), fl!("traces-pods-file")),
        };
        let key = id.to_owned();
        let selector = format!("pod-header-{id}");
        let hover = theme.active;
        let header = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .role(Role::Button)
            .aria_label(group.title.clone())
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(hover)))
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .child(look.tag(scope, tone))
            .child(
                look.mono(group.title.clone())
                    .flex_1()
                    .min_w(px(155.))
                    .max_w_full()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate(),
            )
            .child(
                look.muted(fl!("traces-pods-members", count = group.members.len()))
                    .text_color(rgb(theme.subtext())),
            )
            .child(
                look.label(if folded {
                    fl!("traces-pods-expand")
                } else {
                    fl!("traces-pods-collapse")
                })
                .text_color(rgb(theme.subtext())),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(page) = &mut this.traces.page {
                    if !page.pods.folded.remove(&key) {
                        page.pods.folded.insert(key.clone());
                    }
                    cx.notify();
                }
            }));
        div()
            .min_w_0()
            .flex_none()
            .rounded(px(corners::SMALL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .overflow_hidden()
            .child(header)
            .when(!folded, |card| {
                card.children(
                    group
                        .members
                        .values()
                        .map(|row| self.pod_member(look, id, row, cx)),
                )
            })
    }

    fn pod_member(&self, look: &Look, id: &str, row: &Row, cx: &mut Context<Self>) -> Div {
        let theme = &look.theme;
        let item = &row.item;
        let selector = format!("pod-chat-{id}-{}", item.id);
        let name = row
            .chat
            .as_ref()
            .and_then(|d| d.title.clone())
            .unwrap_or_else(|| safe_text(&item.label, 160));
        let place = row
            .chat
            .as_ref()
            .map(|d| format!("{} · {}", d.label, safe_text(&item.label, 160)));
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .px_3()
            .py_2()
            .border_t_1()
            .border_color(rgb(theme.active))
            .child(
                div()
                    .flex_1()
                    .min_w(px(150.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .when_some(place, |col, place| {
                        col.child(
                            look.muted(place)
                                .text_color(rgb(theme.subtext()))
                                .truncate(),
                        )
                    })
                    .when_some(item.detail.as_ref(), |col, detail| {
                        col.child(
                            look.mono(safe_text(detail, 320))
                                .text_color(rgb(theme.subtext()))
                                .truncate(),
                        )
                    }),
            )
            .when_some(item.badge.as_ref(), |line, badge| {
                let tone = match badge.tone {
                    RailTone::Success => look.hue(2),
                    RailTone::Purple => look.hue(5),
                    RailTone::Muted => theme.subtext(),
                    _ => look.hue(4),
                };
                line.child(
                    look.badge_in(safe_text(&badge.text, 24), tone)
                        .max_w_full()
                        .truncate(),
                )
            })
            .map(|line| {
                if let Some(dest) = row.chat.clone() {
                    line.child(
                        look.compact_button(
                            SharedString::from(selector.clone()),
                            fl!("traces-pods-open-chat"),
                        )
                        .debug_selector(move || selector.clone())
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.visit_pod_chat(&dest, window, cx),
                        )),
                    )
                } else {
                    line.child(look.muted(fl!("traces-pods-peer")))
                }
            })
    }
}

#[cfg(any(test, feature = "integration-test"))]
impl Board {
    pub(super) fn fixture(&mut self) {
        self.visible = true;
        self.next = Some(Instant::now() + Duration::from_secs(60));
        self.groups.clear();
        #[rustfmt::skip]
        let examples = [
            (1, RailTone::Warning, "src/network/retry.rs · TIMEOUT", [ // i18n: data
                ("Codex #28c4e7", "Framework", "Handle slow connections", "fix/retry-delay", "Edited", RailTone::Accent), // i18n: data
                ("Claude #1bf091", "Studio", "Adjust the default timeout", "fix/timeout", "Commit 41b2ce8a", RailTone::Success), // i18n: data
            ]),
            (2, RailTone::Accent, "src/chat/rail.rs", [
                ("Gemini #811d32", "Studio", "Keep pull requests expanded", "ui/pr-expansion", "Planned", RailTone::Purple), // i18n: data
                ("Codex #77fd40", "MacBook", "Remember the width of the rail", "ui/rail-width", "Edited", RailTone::Accent), // i18n: data
            ]),
            (3, RailTone::Muted, "docs/pods", [ // i18n: data
                ("Claude #938ae1", "Framework", "Update user guide", "guide.md", "Edited", RailTone::Accent), // i18n: data
                ("Codex #ad3074", "Framework", "Check the examples", "examples.md", "Planned", RailTone::Purple), // i18n: data
            ]),
        ];
        for (i, scope, title, agents) in examples {
            let mut members = BTreeMap::new();
            for (j, (agent, host, task, branch, action, tone)) in agents.into_iter().enumerate() {
                let id = format!("member-{i}-{j}");
                members.insert(
                    id.clone(),
                    Row {
                        item: RailCheckItem {
                            id: id.clone(),
                            label: agent.into(),
                            detail: Some(branch.into()),
                            checked: tone == RailTone::Success,
                            interactive: false,
                            badge: Some(sheprd_chat_protocol::RailBadge {
                                text: action.into(),
                                tone,
                            }),
                        },
                        chat: Some(Destination {
                            host: host.into(),
                            label: host.into(),
                            target: AgentTarget::Pane(id.clone()),
                            endpoint: EndpointId::random(),
                            pane: id,
                            title: Some(task.into()),
                        }),
                    },
                );
            }
            self.groups.insert(
                format!("group-{i}"),
                Roster {
                    title: title.into(),
                    scope,
                    members,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests;
