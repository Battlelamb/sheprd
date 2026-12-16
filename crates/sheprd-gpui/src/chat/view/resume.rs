//! The composer picker shared by `/resume` and `/suggestions`. Resume lists the
//! project's earlier sessions, newest first, as two lines each: the title,
//! marked when a chat already runs it, then the agent, branch, message
//! count, and when it last changed.

use std::time::{SystemTime, UNIX_EPOCH};

use super::super::{
    chats::{ChatPane, Menu},
    resume::{Listed, Resumable, matching},
};
use crate::i18n::fl;
use crate::{SheprdWindow, config::corners, notifications::safe_text};
use gpui::{prelude::*, *};

/// Maximum width of either composer picker.
const WIDTH: f32 = 420.;

/// What a row's second line says of `row`, `now` in Unix seconds.
pub(in crate::chat) fn details(row: &Resumable, now: i64) -> String {
    let mut parts = vec![row.agent.display_name().to_owned()];
    parts.extend(row.branch.as_deref().map(|branch| safe_text(branch, 60)));
    parts.push(fl!("chat-resume-messages", count = row.messages));
    parts.extend(
        row.updated_at
            .map(|updated| crate::ago::text(crate::ago::since(updated / 1000, now))),
    );
    parts.join(" · ")
}

impl SheprdWindow {
    /// Both slash pickers keep the search field above their scrolling rows.
    pub(super) fn render_chat_picker(
        &self,
        chat: &ChatPane,
        below: bool,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (name, suggestions) = match chat.menu.as_ref()? {
            Menu::Resume => ("resume", None),
            Menu::Suggestions(rows) => ("suggestions", Some(rows)),
            _ => return None,
        };
        let theme = &self.theme;
        let search = chat.menu_search.as_ref().map(|(search, _)| search.clone());
        let query = search
            .as_ref()
            .map(|search| search.read(cx).text().to_owned())
            .unwrap_or_default();
        let search = div()
            .flex_none()
            .debug_selector(move || format!("chat-{name}-search"))
            .mx(px(4.))
            .mb(px(4.))
            .px(px(6.))
            .h(px(30.))
            .flex()
            .items_center()
            .rounded(px(corners::SMALL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.background))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(search);
        let mut rows = Vec::new();
        let note = match suggestions {
            Some(found) => self.chat_suggestion_rows(chat, found, &query, &mut rows, cx),
            None => self.chat_resume_rows(chat, &query, &mut rows, cx),
        };
        rows.extend(note.map(|note| {
            div()
                .debug_selector(move || format!("chat-{name}-none"))
                .px(px(8.))
                .py(px(4.))
                .text_color(rgb(theme.muted))
                .child(note)
                .into_any_element()
        }));
        let max = super::composer::popover_max_height(chat, below, height, px(380.), cx);
        Some(
            div()
                .absolute()
                .when(below, |frame| frame.top_0().max_h_full().flex().flex_col())
                .when(!below, |frame| frame.bottom(relative(1.)))
                .left(px(12.))
                .right(px(12.))
                .max_w(px(WIDTH))
                .child(
                    div()
                        .id(format!("chat-{name}-popover"))
                        .debug_selector(move || format!("chat-{name}-popover"))
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .max_h(max)
                        .overflow_hidden()
                        .rounded(px(corners::CONTROL))
                        .border_1()
                        .border_color(rgb(theme.active))
                        .bg(rgb(theme.surface))
                        .shadow_md()
                        .child(search)
                        .child(
                            div()
                                .id(format!("chat-{name}-rows"))
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .children(rows),
                        ),
                )
                .into_any_element(),
        )
    }

    fn chat_resume_rows(
        &self,
        chat: &ChatPane,
        query: &str,
        rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let theme = &self.theme;
        let pane_id = chat.target.pane_id.clone();
        let small = self.chat_small_text();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        match self.chat_resumable(chat) {
            Listed::Loading => Some(fl!("chat-resume-loading")),
            Listed::Failed(why) => Some(fl!("chat-resume-failed", error = why)),
            Listed::Rows(found) => {
                let mut any = false;
                for (index, row) in matching(found, query).enumerate() {
                    any = true;
                    let open = self.chat_running(&row.session).is_some();
                    let title = row.title.as_deref().map_or_else(
                        || fl!("chat-resume-untitled"),
                        |title| safe_text(title, 120),
                    );
                    let pane = pane_id.clone();
                    let picked = row.clone();
                    rows.push(
                        div()
                            .id(("chat-resume-row", index))
                            .debug_selector(move || format!("chat-resume-row-{index}"))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded(px(corners::SMALL))
                            .cursor_pointer()
                            .hover(|row| row.bg(rgb(theme.active)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(title),
                                    )
                                    .when(open, |line| {
                                        line.child(
                                            div()
                                                .flex_none()
                                                .text_size(small)
                                                .text_color(rgb(theme.primary()))
                                                .child(fl!("chat-resume-open")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(small)
                                    .text_color(rgb(theme.subtext()))
                                    .child(details(row, now)),
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.pick_chat_resume(&pane, picked.clone(), window, cx);
                            }))
                            .into_any_element(),
                    );
                }
                match (any, found.is_empty()) {
                    (true, _) => None,
                    (false, true) => Some(fl!("chat-resume-empty")),
                    (false, false) => Some(fl!("chat-resume-no-match")),
                }
            }
        }
    }
}
