//! The composer's text shortcuts button and its popover: a search field,
//! the shortcuts as one line each (marked, and truncated to fit), and a way
//! to the page that edits them. It grows in and fades out through `crate::motion`,
//! reversing from where it is when toggled midway.

use crate::chat::{
    chats::{ChatPane, Menu},
    shortcuts::{Picked, found},
};
use crate::i18n::fl;
use crate::{
    SheprdWindow,
    config::{Theme, corners},
    notifications::safe_text,
    text_shortcuts::Store,
};
use gpui::{prelude::*, *};

pub(super) const TEXT_SHORTCUT_ICON: &str = "icons/note.svg";

/// How far the popover rises into place as it opens.
const RISE: f32 = 6.;
/// The popover's width; narrower panes clip it as they clip the menus.
const WIDTH: f32 = 360.;
/// A shortcut's mark, a little smaller than its label.
const MARK: f32 = 12.;

/// A shortcut's text on one line, for a row too short to wrap it.
pub(in crate::chat) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The mark before a shortcut's label, the same as in the phones' menus: a
/// pin for a pinned one, a speech bubble for the rest. Screen readers hear
/// the pin as "Pinned"; the bubble says nothing the list does not.
pub(in crate::chat) fn shortcut_mark(
    row: &'static str,
    index: usize,
    pinned: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let (icon, kind) = if pinned {
        ("icons/pin.svg", "pin")
    } else {
        ("icons/chat.svg", "bubble")
    };
    div()
        .id("shortcut-mark")
        .debug_selector(move || format!("{row}-{kind}-{index}"))
        .when(pinned, |mark| {
            mark.role(Role::Image)
                .aria_label(fl!("chat-shortcuts-pinned"))
        })
        .flex_none()
        .flex()
        .items_center()
        .child(
            svg()
                .path(icon)
                .size(px(MARK))
                .text_color(rgb(theme.subtext())),
        )
}

/// How the popover says several shortcuts can be added to the draft before sending.
fn stage_hint() -> String {
    if cfg!(target_os = "macos") {
        fl!("chat-shortcuts-stage-macos")
    } else {
        fl!("chat-shortcuts-stage")
    }
}

impl SheprdWindow {
    /// The button beside the composer's + that opens the popover.
    pub(super) fn render_chat_shortcuts_button(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let open = chat.menu == Some(Menu::Shortcuts);
        let pane_id = chat.target.pane_id.clone();
        let hint = SharedString::from(fl!("chat-shortcuts-button"));
        let (foreground, surface) = (theme.foreground, theme.surface);
        let ink = if open { foreground } else { theme.subtext() };
        self.chat_composer_action("chat-shortcuts", TEXT_SHORTCUT_ICON, ink)
            .when(open, |button| button.bg(rgb(theme.active)))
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
                this.toggle_chat_shortcuts(&pane_id, window, cx);
            }))
    }

    /// The popover over the composer while it is open or still closing.
    pub(super) fn render_chat_shortcuts(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let now = crate::motion::now();
        // Unit tests see it open or closed at once, as `motion::pop_in` does,
        // so geometry checks need not wait out the motion.
        let shown = if cfg!(test) {
            f32::from(u8::from(chat.shortcuts.is_open()))
        } else {
            chat.shortcuts.shown(now)
        };
        if shown <= 0. {
            return None;
        }
        let theme = &self.theme;
        let open = chat.menu == Some(Menu::Shortcuts);
        let pane_id = chat.target.pane_id.clone();
        // While another menu is open its own field is drawn there, so a
        // popover still fading out leaves its place empty.
        let search = chat
            .menu_search
            .as_ref()
            .filter(|_| chat.menu.is_none() || open)
            .map(|(search, _)| search.clone());
        let query = search
            .as_ref()
            .map(|search| search.read(cx).text().to_owned())
            .unwrap_or_default();
        let list = Store::current(cx);
        let small = self.chat_small_text();
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(
            div()
                .debug_selector(|| "chat-shortcuts-search".into())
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
                .children(search)
                .into_any_element(),
        );
        let mut any = false;
        for (index, shortcut) in found(&list.shortcuts, &query).enumerate() {
            any = true;
            let pane = pane_id.clone();
            let id = shortcut.id.clone();
            let text = shortcut.text.clone();
            let has_title = !shortcut.title.is_empty();
            let preview = safe_text(&one_line(&shortcut.text), 200);
            let staged_count = chat
                .pending_shortcut_uses
                .iter()
                .filter(|used| *used == &shortcut.id)
                .count();
            rows.push(
                div()
                    .id(("chat-shortcut", index))
                    .debug_selector(move || format!("chat-shortcut-{index}"))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w_0()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(corners::SMALL))
                    .cursor_pointer()
                    .hover(|row| row.bg(rgb(theme.active)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(shortcut_mark(
                        "chat-shortcut",
                        index,
                        shortcut.pinned,
                        theme,
                    ))
                    .when(has_title, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .max_w(px(150.))
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(safe_text(&shortcut.label(), 80)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(small)
                                .text_color(rgb(theme.subtext()))
                                .child(preview.clone()),
                        )
                    })
                    .when(!has_title, |row| {
                        row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(preview),
                        )
                    })
                    .when(staged_count > 0, |row| {
                        row.child(
                            div()
                                .debug_selector(move || format!("chat-shortcut-staged-{index}"))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(2.))
                                .px(px(5.))
                                .py(px(1.))
                                .rounded(px(corners::SMALL))
                                .bg(rgb(theme.active))
                                .text_size(px(10.))
                                .text_color(rgb(theme.foreground))
                                .child(
                                    svg()
                                        .path("icons/check.svg")
                                        .size(px(9.))
                                        .text_color(rgb(theme.foreground)),
                                )
                                .when(staged_count > 1, |badge| {
                                    badge.child(format!("×{staged_count}"))
                                }),
                        )
                    })
                    .when(open, |row| {
                        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if crate::keymap::secondary(&event.modifiers()) {
                                this.stage_chat_shortcut(
                                    &pane,
                                    &id,
                                    &text,
                                    Picked::Button,
                                    window,
                                    cx,
                                );
                            } else {
                                this.toggle_chat_shortcuts(&pane, window, cx);
                                this.use_chat_shortcut(
                                    &pane,
                                    &id,
                                    &text,
                                    Picked::Button,
                                    window,
                                    cx,
                                );
                            }
                        }))
                    })
                    .into_any_element(),
            );
        }
        if !any {
            let note = if list.shortcuts.is_empty() {
                fl!("chat-shortcuts-empty")
            } else {
                fl!("chat-shortcuts-no-match")
            };
            rows.push(
                div()
                    .debug_selector(|| "chat-shortcuts-none".into())
                    .px(px(8.))
                    .py(px(4.))
                    .text_color(rgb(theme.muted))
                    .child(note)
                    .into_any_element(),
            );
        }
        let footer = {
            let pane = pane_id.clone();
            let edit = div()
                .id("chat-shortcuts-edit")
                .debug_selector(|| "chat-shortcuts-edit".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(corners::SMALL))
                .text_color(rgb(theme.subtext()))
                .cursor_pointer()
                .hover(|row| row.bg(rgb(theme.active)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(svg().path("icons/pencil.svg").size(px(11.)))
                .child(fl!("chat-shortcuts-edit"))
                .when(open, |row| {
                    row.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.edit_chat_shortcuts(&pane, window, cx);
                    }))
                });
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .mt(px(4.))
                .pt(px(4.))
                .border_t_1()
                .border_color(rgb(theme.active))
                .child(edit)
                .when(any, |bar| {
                    bar.child(
                        div()
                            .debug_selector(|| "chat-shortcuts-stage-hint".into())
                            .min_w_0()
                            .truncate()
                            .pr(px(8.))
                            .text_size(small)
                            .text_color(rgb(theme.muted))
                            .child(stage_hint()),
                    )
                })
        };
        let moving = !cfg!(test) && chat.shortcuts.moving(now);
        Some(
            div()
                .absolute()
                .bottom(relative(1.))
                .left(px(12.))
                .w(px(WIDTH))
                .child(
                    div()
                        .id("chat-shortcuts-popover")
                        .debug_selector(|| "chat-shortcuts-popover".into())
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .relative()
                        .top(px((1. - shown) * RISE))
                        .opacity(shown)
                        .flex()
                        .flex_col()
                        .p(px(4.))
                        .rounded(px(corners::CONTROL))
                        .border_1()
                        .border_color(rgb(theme.active))
                        .bg(rgb(theme.surface))
                        .shadow_md()
                        .child(
                            div()
                                .id("chat-shortcuts-rows")
                                .flex()
                                .flex_col()
                                .max_h(px(300.))
                                .overflow_y_scroll()
                                .children(rows),
                        )
                        .child(footer),
                )
                .when(moving, |frame| {
                    // Draws the next frame while it is still moving.
                    frame.child(
                        canvas(
                            |_, window, _| window.request_animation_frame(),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_0(),
                    )
                })
                .into_any_element(),
        )
    }
}
