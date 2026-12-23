//! The merge controls under the branch's own pull request in the rail's
//! Pull requests section. While it is open and ready, Merge now shows: the
//! first click arms it, the second merges. Until then Merge when ready takes
//! its place, which merges it once it can and asks the chat's agent to fix
//! what stands in the way ([`crate::chat::rail_merge::Auto`]). The verdict
//! above says why it cannot merge yet.

use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        rail_merge::{AUTO_MERGE, MERGE_CLI, MERGE_NOW, MergeButton},
    },
    config::corners,
    i18n::fl,
    pull_request::{PullRequest, State},
};
use gpui::{prelude::*, *};

/// How a merge control looks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Neutral,
    Outline,
    Primary,
    Warning,
}

/// What merging `pr` is called: adding it to its base's merge queue when
/// the base has one.
pub(super) fn merge_label(pr: &PullRequest) -> String {
    if pr.merge_queue {
        fl!("chat-rail-merge-queue")
    } else {
        fl!("chat-rail-merge-now")
    }
}

/// Whether `pr` gets merge controls: open, and not already in its merge
/// queue unless merge when ready (`auto`) follows it.
pub(super) fn has_controls(pr: &PullRequest, auto: bool) -> bool {
    pr.state == State::Open && (auto || !pr.is_in_merge_queue)
}

impl SheprdWindow {
    /// The merge controls under pull request `pr`, the branch's own, or
    /// nothing once it is merged, closed, or in its merge queue.
    pub(super) fn render_chat_rail_merge_now(
        &self,
        chat: &ChatPane,
        pr: &PullRequest,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let pane = chat.target.pane_id.clone();
        let auto = self.rail_merge.auto(&pr.url);
        if !has_controls(pr, auto.is_some()) {
            return None;
        }
        let label = merge_label(pr);
        let (state, label) = self.rail_merge_button(&pane, MERGE_NOW, &pr.url, &label);
        let merge = |id, label: String, look| {
            let (pane, url) = (pane.clone(), pr.url.clone());
            self.rail_merge_pill(id, label, look).on_click(cx.listener(
                move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.click_rail_merge(&pane, id, &url, window, cx);
                },
            ))
        };
        let toggle = |label, look| {
            let (pane, url) = (pane.clone(), pr.url.clone());
            self.rail_merge_pill(AUTO_MERGE, label, look)
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.rail_merge.toggle_auto(&pane, &url);
                    cx.notify();
                }))
        };
        let row = div().flex().flex_col().gap(px(6.));
        let row = match (auto, state) {
            (_, MergeButton::Merging) => row.child(merge(MERGE_NOW, label, Look::Neutral)),
            (Some(auto), _) => {
                let label = if auto.stopped {
                    fl!("chat-rail-auto-merge-stopped")
                } else {
                    fl!("chat-rail-auto-merge-on")
                };
                row.child(toggle(label, Look::Warning))
            }
            (None, MergeButton::Ready) => row.child(merge(MERGE_NOW, label, Look::Primary)),
            (None, MergeButton::Confirm) => row.child(merge(MERGE_NOW, label, Look::Warning)),
            (None, MergeButton::Blocked) => {
                row.child(toggle(fl!("chat-rail-auto-merge"), Look::Neutral))
            }
        };
        let row = if state != MergeButton::Merging && self.rail_merge.offers_cli(pr) {
            let (state, label) =
                self.rail_merge_button(&pane, MERGE_CLI, &pr.url, &fl!("chat-rail-merge-cli"));
            let look = if state == MergeButton::Confirm {
                Look::Warning
            } else {
                Look::Outline
            };
            row.child(merge(MERGE_CLI, label, look))
        } else {
            row
        };
        let theme = &self.theme;
        let small = self.chat_small_text();
        let log = auto.map(|auto| auto.log.clone()).unwrap_or_default();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(row)
                .when(!log.is_empty(), |col| {
                    col.child(
                        div()
                            .debug_selector(|| "chat-rail-auto-merge-log".into())
                            .flex()
                            .flex_col()
                            .pl(px(6.))
                            .border_l_2()
                            .border_color(rgb(theme.active))
                            .text_size(small * 0.9)
                            .text_color(rgb(theme.muted))
                            .children(log.into_iter().map(|line| div().child(line))),
                    )
                }),
        )
    }

    fn rail_merge_pill(&self, id: &'static str, label: String, look: Look) -> Stateful<Div> {
        let theme = &self.theme;
        let hues = super::super::Hues::of(theme);
        let fill = theme.primary();
        let active = theme.active;
        let (bg, border, text) = match look {
            Look::Neutral => (rgb(active).opacity(0.), rgb(active), rgb(theme.foreground)),
            Look::Outline => (rgb(fill).opacity(0.), rgb(fill), rgb(fill)),
            Look::Primary => (rgb(fill), rgb(fill), rgb(theme.text_on(fill))),
            Look::Warning => (
                rgb(hues.yellow).opacity(0.16),
                rgb(hues.yellow).opacity(0.45),
                rgb(hues.yellow),
            ),
        };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .w_full()
            .min_w_0()
            .h(px(26.))
            .px(px(8.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(text)
            .text_size(self.chat_small_text())
            .font_weight(FontWeight::SEMIBOLD)
            .flex()
            .items_center()
            .justify_center()
            .when(look == Look::Neutral, |button| {
                button.hover(move |style| style.bg(rgb(active)))
            })
            .when(look == Look::Primary, |button| {
                let hover = crate::config::mix(fill, theme.foreground, 12);
                button.hover(move |style| style.bg(rgb(hover)))
            })
            .cursor_pointer()
            .role(Role::Button)
            .child(div().truncate().child(label))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }
}
