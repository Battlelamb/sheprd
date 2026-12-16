//! The checkpoint ruler follows the turns mod's geometry. Only visible turns
//! get elements, and the same expanding slots handle clicks and previews.
use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        turns::{MARGINS, SPACING, gutter, history::History, marker, reading, stack},
    },
    checkpoint::{Checkout, Checkpoint, direct},
    config::{Theme, corners},
    i18n::fl,
    motion,
    notifications::safe_text,
};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::EntryId;
use std::{rc::Rc, time::Duration};

mod lens;
use lens::Lens;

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
        // Follow the transcript probe immediately, independently of Git polling.
        let spot = self.chat_turns.get(&history.stamp.pane)?;
        let selected = chat.seeking().or_else(|| {
            reading(&history.rows, spot.top, chat.glide.following()).map(|turn| turn.entry)
        });
        let available = f32::from(spot.area.size.height);
        let (_, stack_height) = stack(history.rows.len(), available);
        let height = (stack_height - MARGINS).max(SPACING).min(available);
        let width = gutter(f32::from(spot.area.size.width), self.config.chat.max_width).min(52.);
        Some(
            div()
                .absolute()
                .left_0()
                .top(px((available - height) / 2.))
                .w(px(width))
                .h(px(height))
                .child(Ruler {
                    owner: cx.entity().downgrade(),
                    history,
                    selected,
                    width,
                    height,
                })
                .into_any_element(),
        )
    }
}

#[derive(IntoElement)]
struct Ruler {
    owner: WeakEntity<SheprdWindow>,
    history: Rc<History>,
    selected: Option<EntryId>,
    width: f32,
    height: f32,
}

impl RenderOnce for Ruler {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pane = &self.history.stamp.pane;
        let key = SharedString::from(format!("turn-ruler-{pane}-{}", self.history.target.chat));
        let lens = window.use_keyed_state(key.clone(), cx, |_, _| Lens::default());
        let rows = &self.history.rows;
        let selected = rows.iter().position(|row| Some(row.entry) == self.selected);
        let (page, frame) = lens.update(cx, |lens, cx| {
            let page = lens.page(rows.len(), self.height, selected);
            let frame = lens.frame(motion::now(), cx.reduce_motion() || cfg!(test));
            (page, frame)
        });
        if frame.moving {
            window.request_animation_frame();
        }
        let max = rows.len() - page.len();
        let mut rail = div()
            .id(key)
            .size_full()
            .flex()
            .flex_col()
            .on_hover({
                let lens = lens.clone();
                move |over, _, cx| {
                    if !over {
                        lens.update(cx, |lens, cx| {
                            lens.leave(motion::now());
                            cx.notify();
                        });
                    }
                }
            })
            .on_scroll({
                let lens = lens.clone();
                move |event: &ScrollEvent, _, cx| {
                    cx.stop_propagation();
                    let delta = f32::from(event.delta.pixel_delta(px(SPACING)).y);
                    lens.update(cx, |lens, cx| {
                        lens.scroll(delta, max);
                        cx.notify();
                    });
                }
            });
        let Some(owner) = self.owner.upgrade() else {
            return rail;
        };
        let theme = &owner.read(cx).theme;
        // Leave room for the green dot even at maximum magnification.
        let scale = ((self.width - 16.) / 34.).min(1.);
        for (slot, index) in page.enumerate() {
            let influence = frame.influence(slot);
            let row = &rows[index];
            let entry = row.entry;
            let chosen = Some(index) == selected;
            let linked = row.hidden.is_none() && self.history.links.contains_key(&entry);
            let base = if chosen {
                16.
            } else if row.hidden.is_some() {
                12.
            } else {
                6.
            };
            let width = scale * (base + 18. * influence);
            let ink = if chosen { theme.primary() } else { theme.muted };
            let lens = lens.clone();
            let history = self.history.clone();
            let owner = self.owner.clone();
            let jump = owner.clone();
            let pane = pane.clone();
            rail = rail.child(
                div()
                    .id(("turn-tick", entry.0))
                    .debug_selector(move || format!("turn-tick-{}", entry.0))
                    .role(Role::Button)
                    .aria_label(row.label.clone())
                    .flex_1()
                    .min_h_0()
                    // Moonframe scales its default spread by (magnification - 1) / 3.5.
                    .flex_grow(1. + (1.8 * 3. / 3.5) * influence)
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .pl(px(8.))
                    .w_full()
                    .cursor_pointer()
                    .child(
                        div()
                            .debug_selector(move || format!("turn-mark-{}", entry.0))
                            .w(px(width))
                            .h(px((if chosen { 4. } else { 2. }) + 4. * influence))
                            .rounded_full()
                            .bg(rgb(ink)),
                    )
                    .when(linked && frame.strength > 0., |tick| {
                        tick.child(
                            div()
                                .debug_selector(move || format!("turn-checkpoint-{}", entry.0))
                                .size(px(4.))
                                .rounded_full()
                                .opacity(frame.strength)
                                .bg(rgb(theme.ink(theme.palette[2]))),
                        )
                    })
                    .on_hover(move |over, _, cx| {
                        if *over {
                            lens.update(cx, |lens, cx| {
                                lens.point(slot, motion::now());
                                cx.notify();
                            });
                        }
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
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ =
                            jump.update(cx, |this, cx| this.go_to_chat_turn(&pane, entry.0, cx));
                    }),
            );
        }
        rail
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
