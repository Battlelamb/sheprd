//! The header above row 0 when older entries remain in the chat's kept on-disk
//! thread, are currently loading, or were trimmed.

use super::{
    super::{chats::HISTORY_PAGE_LIMIT, session::HistoryState},
    layout::{Row, Side, layout_for},
};
use crate::{SheprdWindow, i18n::fl};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, TurnEnd, TurnSummary};

impl SheprdWindow {
    pub(super) fn render_chat_history_header(
        &self,
        pane_id: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chat = self.chats.pane(pane_id)?;
        let state = chat.session.history_state();
        let older = chat.session.older_prompts().count();
        if state == HistoryState::Complete {
            return None;
        }
        let theme = &self.theme;
        let pane = pane_id.to_owned();
        let control: AnyElement = match state {
            HistoryState::Available => {
                let label = if older > 0 {
                    fl!("chat-history-load-count", count = older)
                } else {
                    fl!("chat-history-load")
                };
                div()
                    .id("chat-history-load")
                    .debug_selector(|| "chat-history-load".into())
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(|button| button.text_color(rgb(theme.foreground)))
                    .child(label)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(chat) = this.chats.pane_mut(&pane) {
                            chat.glide.user_scrolled();
                            chat.load_earlier_history(HISTORY_PAGE_LIMIT);
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            }
            HistoryState::Loading(_) => div()
                .debug_selector(|| "chat-history-loading".into())
                .child(if older > 0 {
                    fl!("chat-history-loading-count", count = older)
                } else {
                    fl!("chat-history-loading")
                })
                .into_any_element(),
            HistoryState::Trimmed => div()
                .debug_selector(|| "chat-history-trimmed".into())
                .child(fl!("chat-history-trimmed"))
                .into_any_element(),
            HistoryState::Complete => return None,
        };
        let layout = layout_for(self.config.chat.layout);
        let look = self.chat_look();
        let rule = Entry {
            id: EntryId(0),
            kind: EntryKind::Turn(TurnSummary {
                patch: None,
                duration_ms: 0,
                ended_ms: None,
                end: TurnEnd::Done,
                tokens: None,
            }),
        };
        let agent = chat.session.agent().to_owned();
        Some(layout.row(
            Row {
                entry: &rule,
                previous: None,
                previous_guest: None,
                next: Some(Side::User),
                agent: &agent,
                live: false,
                current: false,
                expanded: false,
                tool: None,
                content: layout.turn(control, &look),
            },
            &look,
        ))
    }
}
