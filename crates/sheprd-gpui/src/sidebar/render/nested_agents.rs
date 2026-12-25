//! Agents listed under the workspace they run in, for
//! `agents_placement = "nested"`: the same rows as the agents section, a
//! step further in than their workspace, named by the agent alone since the
//! row above names the workspace.

use crate::{
    SheprdWindow,
    browser::Pick,
    sidebar::{
        Listed,
        agents::listed::listed_agents,
        cell::RowContext,
        tab_reorder::{CardLook, CardPaint, Painted as TabPainted, tab_of},
    },
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, rc::Rc};

/// A row's key and the bounds it was painted at.
type Painted = Option<(SharedString, Bounds<Pixels>)>;
type AgentGroup<'a> = (Option<Pick>, Vec<(usize, Listed<'a>)>);

/// Scrolls the focused nested agent into view. The spaces list reveals whole
/// items, and a nested agent sits somewhere inside its workspace's, so its
/// row records where it was painted and the next render scrolls by that.
#[derive(Default)]
pub(crate) struct NestedReveal {
    /// The focused nested agent's row key and its bounds, written in paint.
    painted: Rc<RefCell<Painted>>,
    /// The row last brought into view, so the user's own scrolling of an
    /// unchanged focus is left alone.
    revealed: RefCell<Option<SharedString>>,
    /// The row a frame was requested for because it had not painted yet. One
    /// retry is enough for a row that renders; one that never paints, being
    /// hidden or clipped away, must not keep the window drawing.
    waiting: RefCell<Option<SharedString>>,
}

impl NestedReveal {
    /// Whether a reveal still waits for its row to paint.
    #[cfg(test)]
    pub(in crate::sidebar) fn retrying(&self) -> bool {
        let waiting = self.waiting.borrow();
        waiting.is_some() && *waiting != *self.revealed.borrow()
    }
}

/// How far to scroll so `row` shows between `top` and `bottom`: down to its
/// bottom edge, but never past its top, and zero while it is in view.
fn reveal_shift(row: Bounds<Pixels>, top: Pixels, bottom: Pixels) -> Pixels {
    if row.top() < top {
        top - row.top()
    } else if row.bottom() > bottom {
        (bottom - row.bottom()).max(top - row.top())
    } else {
        px(0.)
    }
}

impl SheprdWindow {
    /// The label used by the tab strip, made safe for a sidebar row.
    pub(super) fn nested_agent_tab_name(&self, agent: &Listed<'_>, cx: &App) -> Option<String> {
        let label = match agent {
            Listed::Herdr1 { agent, snapshot } => snapshot
                .tabs
                .iter()
                .find(|tab| tab.tab_id == agent.tab_id && tab.workspace_id == agent.workspace_id)
                .map(|tab| self.strip_label(snapshot, tab).to_string()),
            Listed::Core(core) => core
                .agent
                .tab
                .parse::<u64>()
                .ok()
                .and_then(|id| cx.try_global::<crate::browser::Store>()?.get(id.into()))
                .map(crate::browser::Tab::label),
        };
        label
            .map(|label| crate::truncate::one_line(&label, 64))
            .filter(|label| !label.is_empty() && label != agent.name().trim())
    }

    /// Rows for endpoint `index`'s agents in `workspace_id`, Herdr 1's and
    /// this computer's Herdr 2 ones, in the panel's order, indented
    /// `indent` past the workspace row drawn in `row_cx`, and the key of the
    /// focused one among them.
    pub(in crate::sidebar) fn nested_agent_rows(
        &self,
        index: usize,
        workspace_id: &str,
        (row_cx, indent): (&RowContext, f32),
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Option<SharedString>, bool) {
        let row_cx = RowContext {
            nest: row_cx.nest + indent,
            host: None,
            ..*row_cx
        };
        let selected = index == self.selected_endpoint;
        let live = if selected {
            &self.live
        } else {
            &self.endpoints[index].live
        };
        let agents = listed_agents(
            vec![(index, live)],
            self.listed_core_agents(index),
            self.agent_sort,
        );
        let ordinary = self.agents_in_tab_order(live.snapshot.as_deref());
        let agents: Vec<_> = agents
            .into_iter()
            .filter(|(_, agent)| agent.workspace() == workspace_id)
            .collect();
        // A split tab has several agent rows. Keep those rows together as a
        // single draggable tab without changing their order inside the tab.
        let agents = if ordinary {
            let mut groups: Vec<AgentGroup<'_>> = Vec::new();
            for entry @ (_, agent) in agents {
                let key = tab_of(&agent);
                if let Some(group) = key.as_ref().and_then(|key| {
                    groups
                        .iter_mut()
                        .find(|(existing, _)| existing.as_ref() == Some(key))
                }) {
                    group.1.push(entry);
                } else {
                    groups.push((key, vec![entry]));
                }
            }
            // The strip's authorities order tabs even when the daemon's agent
            // array (or the core agent list) has not been rebuilt yet.
            let mut tab_order: Vec<Pick> = live
                .snapshot
                .as_ref()
                .into_iter()
                .flat_map(|snapshot| snapshot.tabs.iter())
                .filter(|tab| tab.workspace_id == workspace_id)
                .map(|tab| Pick::Herdr(tab.tab_id.clone()))
                .collect();
            if let Some(store) = cx.try_global::<crate::browser::Store>() {
                let scope = crate::browser::scope(&self.endpoints[index]);
                tab_order.extend(
                    store
                        .in_workspace(&scope, workspace_id)
                        .map(|tab| Pick::Page(tab.id)),
                );
            }
            groups.sort_by_key(|(key, _)| {
                key.as_ref()
                    .and_then(|key| tab_order.iter().position(|candidate| candidate == key))
                    .unwrap_or(usize::MAX)
            });
            groups
                .into_iter()
                .flat_map(|(_, entries)| entries)
                .collect::<Vec<_>>()
        } else {
            agents
        };
        let mut focused = None;
        let mut groups: Vec<(Option<Pick>, Vec<AnyElement>)> = Vec::new();
        let mut row_count = 0;
        for (index, agent) in agents {
            let Some(content) = self.agent_row_content(index, &agent, None, cx) else {
                continue;
            };
            let gap = self.agent_row_gap(row_count);
            row_count += 1;
            let pane = agent.id();
            let agent_focused = agent.focused();
            let mut row = self.agent_cell(index, agent, &row_cx, content, gap, true, cx);
            if ordinary
                && selected
                && let Some(key) = tab_of(&agent)
            {
                let press = key.clone();
                let workspace = workspace_id.to_owned();
                row = row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        if event.click_count == 1 {
                            this.press_nested_tab(
                                press.clone(),
                                &workspace,
                                index,
                                event.position,
                                cx,
                            );
                        }
                    }),
                );
                let painted = self.sidebar_nested_tab_reorder.painted.clone();
                let workspace = workspace_id.to_owned();
                row = row.relative().child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, _, _| {
                            painted.borrow_mut().push(TabPainted {
                                key: key.clone(),
                                workspace: workspace.clone(),
                                endpoint: index,
                            });
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            }
            let row = if selected && agent_focused {
                let key = SharedString::from(format!("{index}-{pane}"));
                let painted = self.sidebar_nested_reveal.painted.clone();
                let painted_key = key.clone();
                focused = Some(key);
                row.relative()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, _, _| {
                                painted.replace(Some((painted_key.clone(), bounds)));
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .into_any_element()
            } else {
                row.into_any_element()
            };
            let group_key = (ordinary && selected).then(|| tab_of(&agent)).flatten();
            if group_key.is_some() && groups.last().is_some_and(|(key, _)| *key == group_key) {
                if let Some((_, rows)) = groups.last_mut() {
                    rows.push(row);
                }
            } else {
                groups.push((group_key, vec![row]));
            }
        }
        let mut rows = Vec::new();
        let mut moving = false;
        let now = crate::motion::now();
        let layout = self.sidebar_nested_tab_reorder.layout(
            workspace_id,
            index,
            live.snapshot.as_deref(),
            self.sidebar_scroll[0].offset().y,
        );
        for (key, children) in groups {
            let Some(key) = key else {
                rows.extend(children);
                continue;
            };
            let CardLook {
                shift,
                carried,
                side,
                moving: sliding,
            } = layout
                .as_ref()
                .map_or_else(CardLook::default, |layout| layout.card(&key, now));
            moving |= sliding;
            let painted = self.sidebar_nested_tab_reorder.cards.clone();
            let card_key = key.clone();
            let selector = match &key {
                Pick::Herdr(id) => format!("nested-tab-card-herdr-{id}"),
                Pick::Page(id) => format!("nested-tab-card-core-{id}"),
            };
            let workspace = workspace_id.to_owned();
            let mut card = div()
                .relative()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .when(shift != px(0.), |card| card.top(shift))
                .when(carried, |card| {
                    card.bg(rgb(self.theme.sidebar_background()))
                        .rounded(px(6.))
                        .shadow_lg()
                        .cursor_grabbing()
                })
                .children(children)
                .when(carried, |card| {
                    card.child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgba((self.theme.foreground << 8) | 0x50)),
                    )
                })
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, _, _| {
                            painted.borrow_mut().push(CardPaint {
                                key: card_key.clone(),
                                workspace: workspace.clone(),
                                endpoint: index,
                                resting: Bounds::new(
                                    point(bounds.origin.x, bounds.origin.y - shift),
                                    bounds.size,
                                ),
                            });
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            if let Some(before) = side {
                let line = div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .h(px(2.))
                    .bg(rgb(self.theme.foreground))
                    .debug_selector(|| "nested-tab-insertion".into());
                card = card.child(if before {
                    line.top_0()
                } else {
                    line.bottom_0()
                });
            }
            rows.push(if carried {
                deferred(card).with_priority(1).into_any_element()
            } else {
                card.into_any_element()
            });
        }
        (rows, focused, moving)
    }

    /// Brings the focused nested agent `key` into the spaces list's view,
    /// below a pinned header `cover` tall, once per newly focused agent.
    /// `None` forgets the last one, so focusing it again reveals it again.
    pub(in crate::sidebar) fn reveal_nested_agent(
        &self,
        key: Option<SharedString>,
        cover: Pixels,
        window: &mut Window,
    ) {
        let reveal = &self.sidebar_nested_reveal;
        let Some(key) = key else {
            reveal.revealed.replace(None);
            reveal.waiting.replace(None);
            return;
        };
        if reveal.revealed.borrow().as_ref() == Some(&key) {
            return;
        }
        let scroll = &self.sidebar_scroll[0];
        let viewport = scroll.bounds();
        let painted = reveal
            .painted
            .borrow()
            .clone()
            .filter(|(painted, _)| *painted == key);
        // The row has not been painted where it now sits, or the list not
        // measured: look again once this frame has painted both.
        let Some((_, row)) = painted.filter(|_| viewport.size.height > px(0.)) else {
            if reveal.waiting.replace(Some(key.clone())).as_ref() == Some(&key) {
                reveal.revealed.replace(Some(key));
            } else {
                window.request_animation_frame();
            }
            return;
        };
        reveal.waiting.replace(None);
        let shift = reveal_shift(row, viewport.top() + cover, viewport.bottom());
        if shift != px(0.) {
            let offset = scroll.offset();
            scroll.set_offset(point(offset.x, offset.y + shift));
            window.request_animation_frame();
        }
        reveal.revealed.replace(Some(key));
    }
}

#[cfg(test)]
mod tests;
