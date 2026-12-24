//! A message Sheprd itself sent to wake the agent: news of a watched pull
//! request, or a report from a chat this one started. It shows as what is
//! new, in one line or a short list as the layout reads, and opens to the
//! whole text the agent got.

use super::{
    disclosure::{HeaderText, chevron},
    layout::{UpdateFold, layout_for},
    *,
};
use crate::notifications::safe_text;
use sheprd_chat_protocol::{Automatic, EntryId, News};

/// Characters shown of an update's one line, or of a row in its list.
const MAX_SHOWN: usize = 320;

/// `text`'s news on one line, or what kind of update it is when it tells
/// none this version can read.
pub(super) fn headline(kind: Automatic, text: &str) -> String {
    match Automatic::headline(text) {
        Some(line) => safe_text(&line, MAX_SHOWN),
        None => name(kind),
    }
}

/// How a layout that names who speaks names the update.
pub(super) fn name(kind: Automatic) -> String {
    match kind {
        Automatic::PullRequests => fl!("chat-automatic-pull-requests"),
        Automatic::Workers => fl!("chat-automatic-workers"),
    }
}

impl SheprdWindow {
    /// The update in entry `id`: its news, and `message`, the whole text,
    /// while it is open.
    pub(super) fn render_chat_automatic(
        &self,
        pane_id: &str,
        id: EntryId,
        kind: Automatic,
        text: &str,
        message: Option<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let expanded = message.is_some();
        let small = self.chat_small_text();
        let header = div()
            .id(("chat-automatic", id.0))
            .debug_selector(move || format!("chat-automatic-{}", id.0))
            .flex()
            .items_center()
            .min_w_0();
        let layout = layout_for(self.config.chat.layout);
        let fold = layout.update_fold();
        // Never larger than the news, which a layout may set small.
        let small = small.min(px(layout.prompt_text(&self.chat_look())));
        let content = match fold {
            UpdateFold::Line => {
                let header = header
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.foreground))
                            .child(headline(kind, text)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(small)
                            .text_color(rgb(theme.subtext()))
                            .child(fl!("chat-automatic-by")),
                    )
                    .child(div().flex_1())
                    .child(chevron(expanded, theme));
                div().child(self.chat_disclosure(
                    header,
                    pane_id,
                    id,
                    expanded,
                    HeaderText::Label,
                    cx,
                ))
            }
            UpdateFold::List => {
                let news = if expanded {
                    Vec::new()
                } else {
                    Automatic::news(text)
                };
                let url = Automatic::news(text).into_iter().find_map(|news| news.url);
                let label = if expanded {
                    fl!("chat-automatic-hide")
                } else {
                    fl!("chat-automatic-show")
                };
                let header = header
                    .flex_none()
                    .gap(px(4.))
                    .child(label)
                    .child(chevron(expanded, theme));
                let foot = div()
                    .pt(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(small)
                    .children(url.map(|url| self.chat_automatic_open(id, url, cx)))
                    .child(self.chat_disclosure(
                        header,
                        pane_id,
                        id,
                        expanded,
                        HeaderText::Label,
                        cx,
                    ));
                return div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .font_weight(FontWeight::NORMAL)
                    .children(news.into_iter().map(list))
                    .children(message)
                    .child(foot);
            }
        };
        content
            .min_w_0()
            .children(message.map(|message| message.pt(px(6.))))
    }

    /// The button that opens the pull request an update is about.
    fn chat_automatic_open(
        &self,
        id: EntryId,
        url: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let label = fl!("chat-automatic-open");
        div()
            .id(("chat-automatic-open", id.0))
            .debug_selector(move || format!("chat-automatic-open-{}", id.0))
            .role(Role::Button)
            .aria_label(label.clone())
            .flex_none()
            .px(px(8.))
            .py(px(2.))
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.active))
            .text_color(rgb(theme.text_on(theme.active)))
            .cursor_pointer()
            .hover(|button| button.opacity(0.8))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                cx.open_url(&url);
            }))
            .child(label)
    }
}

/// One pull request or worker: its name, then a line for each thing new.
fn list(news: News) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(safe_text(&news.subject, MAX_SHOWN))
        .children(
            news.items
                .iter()
                .map(|item| div().child(safe_text(item, MAX_SHOWN))),
        )
}
