//! The composer's drafts button (with a count badge) and its popover:
//! unsent drafts across all chats and worktrees, searchable, with one click
//! switching automatically to the draft's worktree and chat.

use super::{
    super::{
        chats::{ChatPane, Menu},
        drafts::navigate::matching,
    },
    agent_icon,
    shortcuts::one_line,
};
use crate::{SheprdWindow, config::corners, i18n::fl, notifications::safe_text};
use gpui::{prelude::*, *};

/// How far the popover rises into place as it opens.
const RISE: f32 = 6.;
/// The popover's width; narrower panes clip it as they clip the menus.
const WIDTH: f32 = 380.;
/// The fewest drafts that get a search field: one or none needs no search.
pub(super) const MIN_SEARCHED: usize = 2;

/// The drafts popover's motion, and whether its search field has shown since
/// it opened: once shown, the field stays until the popover closes, so the
/// keyboard it may hold is never hidden by a discard or a cleared query.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DraftsMenu {
    motion: crate::motion::Toggle,
    search_shown: bool,
}

impl DraftsMenu {
    /// Opens or closes the popover at `now`; opening with `drafts` saved
    /// decides whether the search field shows from the start.
    pub(crate) fn set(&mut self, open: bool, now: std::time::Instant, drafts: usize) {
        if open && !self.motion.is_open() {
            self.search_shown = drafts >= MIN_SEARCHED;
        }
        self.motion.set(open, now, false);
    }

    /// Whether the search field shows, and so may hold the keyboard.
    pub(crate) fn search_shown(&self) -> bool {
        self.search_shown
    }

    /// Keeps the search field once `drafts` reach [`MIN_SEARCHED`] while
    /// the popover is open, as when another window saves one.
    pub(crate) fn note_drafts(&mut self, drafts: usize) {
        if self.motion.is_open() && drafts >= MIN_SEARCHED {
            self.search_shown = true;
        }
    }
}

/// What the drafts popover shows above its rows for `total` drafts while
/// `query` is typed: nothing but the empty note without drafts, and a search
/// field from [`MIN_SEARCHED`] drafts on, once it has shown since opening, or
/// while a query still filters.
fn popover_chrome(total: usize, query: &str, search_shown: bool) -> (bool, bool) {
    (
        total > 0,
        search_shown || total >= MIN_SEARCHED || !query.is_empty(),
    )
}

/// Compact relative age label for a draft's last edit timestamp.
pub(in crate::chat) fn relative_age(updated_ms: u64, now_ms: u64) -> String {
    let secs = now_ms.saturating_sub(updated_ms) / 1000;
    if secs < 60 {
        fl!("chat-drafts-just-now")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// Text shown inside the drafts icon's count badge, capped at `99+`.
pub(in crate::chat) fn badge_label(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// The framed search field atop the drafts popover.
fn search_row(
    search: Entity<crate::search_input::SearchInput>,
    theme: &crate::config::Theme,
) -> AnyElement {
    div()
        .debug_selector(|| "chat-drafts-search".into())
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
        .child(search)
        .into_any_element()
}

impl SheprdWindow {
    /// The draft icon button beside the composer's shortcuts button, carrying
    /// a count badge whenever unsent drafts exist.
    pub(super) fn render_chat_drafts_button(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let open = chat.menu == Some(Menu::Drafts);
        let count = self.chat_drafts.len();
        let pane_id = chat.target.pane_id.clone();
        let hint = SharedString::from(if count > 0 {
            fl!("chat-drafts-button-count", count = count)
        } else {
            fl!("chat-drafts-button")
        });
        let (foreground, surface) = (theme.foreground, theme.surface);
        let ink = if open { foreground } else { theme.subtext() };
        let fill = theme.primary();
        let on_fill = theme.text_on(fill);
        self.chat_composer_action("chat-drafts", "icons/pencil.svg", ink)
            .relative()
            .aria_label(hint.clone())
            .when(open, |button| button.bg(rgb(theme.active)))
            .when(count > 0, |button| {
                button.child(
                    div()
                        .debug_selector(|| "chat-drafts-badge".into())
                        .absolute()
                        .top(px(0.))
                        .right(px(-1.))
                        .h(px(13.))
                        .min_w(px(13.))
                        .px(px(3.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(surface))
                        .bg(rgb(fill))
                        .text_color(rgb(on_fill))
                        .text_size(px(9.))
                        .line_height(px(10.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(badge_label(count)),
                )
            })
            .tooltip(move |_, cx| {
                cx.new(|_| crate::menu::SettingsHint {
                    text: hint.clone(),
                    foreground,
                    surface,
                })
                .into()
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.toggle_chat_menu(&pane_id, Menu::Drafts, window, cx);
            }))
    }

    /// The popover over (or beneath, on the welcome screen) the composer
    /// listing saved drafts while it is open or still fading out.
    pub(super) fn render_chat_drafts(
        &self,
        chat: &ChatPane,
        below: bool,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = crate::motion::now();
        let reduced = cx.reduce_motion();
        let shown = if cfg!(test) || reduced {
            f32::from(u8::from(chat.drafts_menu.motion.is_open()))
        } else {
            chat.drafts_menu.motion.shown(now)
        };
        if shown <= 0. {
            return None;
        }
        let theme = &self.theme;
        let open = chat.menu == Some(Menu::Drafts);
        let pane_id = chat.target.pane_id.clone();
        let search = chat
            .menu_search
            .as_ref()
            .filter(|_| chat.menu.is_none() || open)
            .map(|(search, _)| search.clone());
        let query = search
            .as_ref()
            .map(|search| search.read(cx).text().to_owned())
            .unwrap_or_default();
        let items = self.chat_draft_items(&pane_id, cx);
        let total = items.len();
        let small = self.chat_small_text();
        let now_ms = super::super::now_ms();
        let (show_header, show_search) =
            popover_chrome(total, &query, chat.drafts_menu.search_shown());
        let header = div()
            .px(px(8.))
            .pt(px(4.))
            .pb(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                svg()
                    .flex_none()
                    .path("icons/pencil.svg")
                    .size(px(12.))
                    .text_color(rgb(theme.primary())),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(fl!("chat-drafts-heading")),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded_full()
                    .bg(rgb(theme.active))
                    .text_size(px(10.))
                    .text_color(rgb(theme.subtext()))
                    .child(total.to_string()),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .text_size(small)
                    .text_color(rgb(theme.muted))
                    .child(fl!("chat-drafts-jump-hint")),
            );
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(search) = search.filter(|_| show_search) {
            rows.push(search_row(search, theme));
        }
        let mut any = false;
        let discard_hint = SharedString::from(fl!("chat-drafts-discard"));
        let (foreground, surface) = (theme.foreground, theme.surface);
        for (index, item) in matching(&items, &query).enumerate() {
            any = true;
            let pane = pane_id.clone();
            let open_place = item.place.clone();
            let discard_place = item.place.clone();
            let icon_path = item.agent.as_deref().map_or("icons/pencil.svg", agent_icon);
            let primary_label = item
                .workspace
                .as_deref()
                .or(item.agent.as_deref())
                .map(|label| safe_text(label, 80))
                .unwrap_or_else(|| fl!("chat-drafts-unnamed"));
            let secondary_agent = item
                .workspace
                .as_deref()
                .and(item.agent.as_deref())
                .filter(|agent| item.workspace.as_deref() != Some(*agent))
                .map(|agent| safe_text(agent, 60));
            let host_label = item.host.as_deref().map(|host| safe_text(host, 60));
            let preview = safe_text(&one_line(&item.text), 200);
            let age = item.updated_ms.map(|updated| relative_age(updated, now_ms));
            let status_pill = if item.current {
                Some(fl!("chat-drafts-current"))
            } else if item.target.is_none() {
                Some(fl!("chat-drafts-closed"))
            } else {
                None
            };
            let discard_tip = discard_hint.clone();
            let discard = div()
                .id(("chat-draft-discard", index))
                .debug_selector(move || format!("chat-draft-discard-{index}"))
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .hover(|button| button.bg(rgb(theme.background)))
                .aria_label(discard_tip.clone())
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::menu::SettingsHint {
                        text: discard_tip.clone(),
                        foreground,
                        surface,
                    })
                    .into()
                })
                .child(
                    svg()
                        .path("icons/trash.svg")
                        .size(px(11.))
                        .text_color(rgb(theme.muted)),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(open, |button| {
                    button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.discard_chat_draft(&discard_place, cx);
                    }))
                });
            rows.push(
                div()
                    .id(("chat-draft", index))
                    .debug_selector(move || format!("chat-draft-{index}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(|row| row.bg(rgb(theme.active)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        svg()
                            .flex_none()
                            .path(icon_path)
                            .size(px(13.))
                            .text_color(rgb(theme.subtext())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(primary_label),
                                    )
                                    .children(secondary_agent.map(|agent| {
                                        div()
                                            .flex_none()
                                            .text_size(small)
                                            .text_color(rgb(theme.muted))
                                            .child(format!("· {agent}"))
                                    }))
                                    .children(host_label.map(|host| {
                                        div()
                                            .flex_none()
                                            .text_size(small)
                                            .text_color(rgb(theme.muted))
                                            .child(format!("· {host}"))
                                    }))
                                    .children(status_pill.map(|label| {
                                        div()
                                            .flex_none()
                                            .px(px(5.))
                                            .py(px(1.))
                                            .rounded(px(corners::SMALL))
                                            .bg(rgb(theme.active))
                                            .text_size(px(10.))
                                            .text_color(rgb(theme.subtext()))
                                            .child(label)
                                    }))
                                    .child(div().flex_1())
                                    .children(age.map(|age| {
                                        div()
                                            .flex_none()
                                            .text_size(px(10.))
                                            .text_color(rgb(theme.muted))
                                            .child(age)
                                    })),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(small)
                                    .text_color(rgb(theme.subtext()))
                                    .child(preview),
                            ),
                    )
                    .child(discard)
                    .when(open, |row| {
                        row.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.open_chat_draft(&pane, &open_place, window, cx);
                        }))
                    })
                    .into_any_element(),
            );
        }
        if !any {
            let note = if total == 0 {
                fl!("chat-drafts-empty")
            } else {
                fl!("chat-drafts-no-match")
            };
            rows.push(
                div()
                    .debug_selector(|| "chat-drafts-none".into())
                    .px(px(8.))
                    .py(px(6.))
                    .text_color(rgb(theme.muted))
                    .child(note)
                    .into_any_element(),
            );
        }
        let moving = !cfg!(test) && !reduced && chat.drafts_menu.motion.moving(now);
        let max = super::composer::popover_max_height(chat, below, height, px(360.), cx);
        let slide = if below {
            -(1. - shown) * RISE
        } else {
            (1. - shown) * RISE
        };
        Some(
            div()
                .absolute()
                .when(below, |frame| frame.top_0().max_h_full().flex().flex_col())
                .when(!below && chat.long_form.open, |frame| frame.bottom(px(66.)))
                .when(!below && !chat.long_form.open, |frame| {
                    frame.bottom(relative(1.))
                })
                .left(px(12.))
                .right(px(12.))
                .max_w(px(WIDTH))
                .child(
                    div()
                        .id("chat-drafts-popover")
                        .debug_selector(|| "chat-drafts-popover".into())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .relative()
                        .top(px(slide))
                        .opacity(shown)
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .min_h_0()
                        .max_h(max)
                        .overflow_hidden()
                        .rounded(px(corners::CONTROL))
                        .border_1()
                        .border_color(rgb(theme.active))
                        .bg(rgb(theme.surface))
                        .shadow_md()
                        .when(show_header, |popover| popover.child(header.flex_none()))
                        .child(
                            div()
                                .id("chat-drafts-rows")
                                .min_h_0()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .children(rows),
                        ),
                )
                .when(moving, |frame| frame.child(super::effects::next_frame()))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{DraftsMenu, popover_chrome};

    #[test]
    fn search_and_heading_appear_only_with_enough_drafts() {
        assert_eq!(popover_chrome(0, "", false), (false, false));
        assert_eq!(popover_chrome(1, "", false), (true, false));
        assert_eq!(popover_chrome(2, "", false), (true, true));
        // A query typed before discarding down to one keeps its field visible.
        assert_eq!(popover_chrome(1, "fix", false), (true, true));
        // So does a field shown since opening, which may hold the keyboard.
        assert_eq!(popover_chrome(1, "", true), (true, true));
    }

    #[test]
    fn a_shown_search_field_stays_until_the_popover_closes() {
        let now = crate::motion::now();
        let mut menu = DraftsMenu::default();
        menu.set(true, now, 1);
        assert!(!menu.search_shown);
        // Another window saves a second draft while it is open.
        menu.note_drafts(2);
        assert!(menu.search_shown);
        // Discarding back to one keeps it.
        menu.note_drafts(1);
        assert!(menu.search_shown);
        menu.set(false, now, 1);
        menu.set(true, now, 1);
        assert!(!menu.search_shown);
        menu.set(false, now, 0);
        menu.note_drafts(3);
        assert!(!menu.search_shown);
    }
}
