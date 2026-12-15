//! Interactive ticks share the conversation outline and jump path with
//! Moonframe. Virtualize long conversations and load patches only on demand.
use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        turns::{SPACING, history::History, marker},
    },
    checkpoint::{Checkout, Checkpoint, direct},
    config::{Theme, corners},
    i18n::fl,
    notifications::safe_text,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::EntryId;
use std::{ops::Range, rc::Rc, time::Duration};

impl SheprdWindow {
    pub(in crate::chat) fn render_turn_ruler(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let history = self
            .chat_turns
            .history
            .clone()
            .filter(|_| self.chat_ruler() && self.has_turn_history(chat))?;
        let count = history.rows.len();
        let available = f32::from(history.stamp.area.size.height);
        let height = available.min(count as f32 * SPACING);
        let scroll = history.scroll.clone();
        let pane = history.stamp.pane.clone();
        Some(
            uniform_list(
                SharedString::from(format!("turn-ruler-{pane}")),
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|index| {
                            let row = history.rows.get(index)?;
                            let entry = row.entry;
                            let selected = Some(entry) == history.selected;
                            let linked = row.hidden.is_none() && history.links.contains_key(&entry);
                            let width = if selected {
                                16.
                            } else if linked || row.hidden.is_some() {
                                12.
                            } else {
                                6.
                            };
                            let ink = if selected {
                                this.theme.primary()
                            } else {
                                this.theme.muted
                            };
                            let history = history.clone();
                            let owner = cx.entity().downgrade();
                            let pane = pane.clone();
                            let label = row.label.clone();
                            Some(
                                div()
                                    .id(("turn-tick", entry.0))
                                    .debug_selector(move || format!("turn-tick-{}", entry.0))
                                    .role(Role::Button)
                                    .aria_label(label)
                                    .group("turn-tick")
                                    .flex()
                                    .items_center()
                                    .gap(px(3.))
                                    .pl(px(6.))
                                    .w_full()
                                    .h(px(SPACING))
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .w(px(width))
                                            .h(px(if selected { 4. } else { 2. }))
                                            .rounded_full()
                                            .bg(rgb(ink))
                                            .group_hover("turn-tick", |mark| {
                                                mark.w(px(18.)).bg(rgb(this.theme.primary()))
                                            }),
                                    )
                                    .when(linked, |tick| {
                                        tick.child(
                                            div()
                                                .size(px(4.))
                                                .rounded_full()
                                                .bg(rgb(this.theme.ink(this.theme.palette[2]))),
                                        )
                                    })
                                    .hoverable_tooltip(move |_, cx| {
                                        cx.new(|_| Card {
                                            owner: owner.clone(),
                                            history: history.clone(),
                                            index,
                                            patch: Patch::Closed,
                                        })
                                        .into()
                                    })
                                    .tooltip_show_delay(Duration::from_millis(40))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.go_to_chat_turn(&pane, entry.0, cx);
                                    })),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&scroll)
            .absolute()
            .left_0()
            .top(px((available - height) / 2.))
            .w(px(32.))
            .h(px(height))
            .into_any_element(),
        )
    }
}

enum Patch {
    Closed,
    Loading,
    Failed,
    Ready(Vec<String>),
}

struct Card {
    owner: WeakEntity<SheprdWindow>,
    history: Rc<History>,
    index: usize,
    patch: Patch,
}

impl Card {
    fn toggle(&mut self, cx: &mut Context<Self>) {
        if matches!(self.patch, Patch::Loading) {
            return;
        }
        if !matches!(self.patch, Patch::Closed) {
            self.patch = Patch::Closed;
            cx.notify();
            return;
        }
        let Some(checkpoint) = self
            .history
            .rows
            .get(self.index)
            .and_then(|row| self.history.links.get(&row.entry))
            .cloned()
        else {
            return;
        };
        let checkout = self.history.target.checkout.clone();
        self.patch = Patch::Loading;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let patch = cx
                .background_executor()
                .spawn(async move { read_patch(&checkout, &checkpoint) })
                .await;
            let _ = this.update(cx, |card, cx| {
                card.patch = patch;
                cx.notify();
            });
        })
        .detach();
    }

    fn actions(&self, entry: EntryId, linked: bool, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(Role::Button)
                .rounded(px(corners::CONTROL))
                .px(px(6.))
                .py(px(5.))
                .cursor_pointer()
                .hover(|b| b.bg(rgb(theme.active)))
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(rgb(theme.active))
            .pt(px(6.))
            .child(
                button("turn-jump")
                    .text_color(rgb(theme.primary()))
                    .child(fl!("checkpoints-jump"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let _ = this.owner.update(cx, |owner, cx| {
                            if owner
                                .chat_turns
                                .history
                                .as_ref()
                                .is_some_and(|h| h.target == this.history.target)
                            {
                                owner.go_to_chat_turn(&this.history.stamp.pane, entry.0, cx);
                            }
                        });
                    })),
            )
            .when(linked, |bar| {
                bar.child(
                    button("turn-restore")
                        .child(fl!("checkpoints-before"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let _ = this.owner.update(cx, |owner, cx| {
                                owner.open_turn_history(&this.history, Some(entry), window, cx)
                            });
                        })),
                )
            })
    }
}

fn read_patch(checkout: &Checkout, checkpoint: &Checkpoint) -> Patch {
    let Some(link) = &checkpoint.turn else {
        return Patch::Failed;
    };
    let Ok(bytes) = direct::diff(
        checkout,
        &link.before,
        Some(&checkpoint.id),
        direct::here_bytes,
    ) else {
        return Patch::Failed;
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text
        .lines()
        .take(257)
        .map(|line| safe_text(line, 300))
        .collect::<Vec<_>>();
    if lines.len() > 256 {
        lines.pop();
        lines.push(fl!("checkpoints-truncated"));
    }
    Patch::Ready(lines)
}

impl Render for Card {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let theme = owner.read(cx).theme.clone();
        let Some(row) = self.history.rows.get(self.index) else {
            return div();
        };
        let checkpoint = self
            .history
            .links
            .get(&row.entry)
            .filter(|_| row.hidden.is_none());
        let mut label = row.label.clone();
        let mut summary = row.summary.clone();
        if let Some(hidden) = row.hidden {
            let gap = marker("", hidden);
            label = gap["label"].as_str().unwrap_or_default().to_owned();
            summary = gap["summary"].as_str().unwrap_or_default().to_owned();
        }
        let green = rgb(theme.ink(theme.palette[2]));
        let red = rgb(theme.ink(theme.palette[1]));
        let muted = rgb(theme.subtext());
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .w(px(338.).min(window.viewport_size().width * 0.9))
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .border_1()
            .border_color(rgb(theme.active))
            .rounded(px(corners::CONTROL + 5.))
            .shadow_lg()
            .p(px(12.))
            .text_size(px(12.))
            .line_height(px(17.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(
                self.history.total.filter(|_| row.hidden.is_none()),
                |card, total| {
                    card.child(
                        div()
                            .text_color(muted)
                            .child(format!("{}/{total}", row.number))
                            .when_some(checkpoint, |header, cp| {
                                header.child(format!(
                                    "  ·  {}",
                                    chrono::DateTime::from_timestamp(cp.created, 0)
                                        .map(|date| date
                                            .with_timezone(&chrono::Local)
                                            .format("%H:%M")
                                            .to_string())
                                        .unwrap_or_default()
                                ))
                            }),
                    )
                },
            )
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(label),
            )
            .when(!summary.is_empty(), |card| {
                card.child(div().line_clamp(3).text_color(muted).child(summary))
            });
        if let Some(cp) = checkpoint {
            let diff = cp.diff;
            let action = match self.patch {
                Patch::Closed => fl!("checkpoints-diff"),
                Patch::Loading => fl!("checkpoints-reading"),
                _ => fl!("checkpoints-hide"),
            };
            card = card.child(
                div()
                    .id("turn-diff")
                    .debug_selector(|| "turn-diff".into())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(5.))
                    .border_t_1()
                    .border_color(rgb(theme.active))
                    .cursor_pointer()
                    .child(
                        div()
                            .text_color(green)
                            .child(format!("+{}", diff.additions)),
                    )
                    .child(div().text_color(red).child(format!("−{}", diff.deletions)))
                    .child(
                        div()
                            .flex_1()
                            .child(fl!("checkpoints-changes", count = diff.files)),
                    )
                    .child(div().text_color(rgb(theme.primary())).child(action))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle(cx)
                    })),
            );
            match &self.patch {
                Patch::Ready(lines) => {
                    card = card.child(
                        div()
                            .id("turn-patch")
                            .max_h(px(190.))
                            .overflow_y_scroll()
                            .text_size(px(11.))
                            .children(lines.iter().map(|line| {
                                let color = match line.as_bytes().first() {
                                    Some(b'+') => green,
                                    Some(b'-') => red,
                                    _ => muted,
                                };
                                div().text_color(color).child(line.clone())
                            })),
                    );
                }
                Patch::Failed => card = card.child(fl!("checkpoints-unavailable")),
                _ => {}
            }
        }
        card.child(self.actions(row.entry, checkpoint.is_some(), &theme, cx))
    }
}
