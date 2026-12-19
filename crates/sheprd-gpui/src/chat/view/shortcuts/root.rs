//! Option A root `+` menu shortcut rows: two-line preview rows, a send-vs-insert
//! mode badge in the heading, prompt-file chips, and a footer hint bar.

use super::{PaletteRow, one_line, shortcut_mark, title};
use crate::{
    SheprdWindow,
    chat::{
        chats::ChatPane,
        shortcuts::{Category, Completion, Pick, RootItem},
    },
    config::{Theme, corners, mix},
    i18n::fl,
    notifications::safe_text,
};
use gpui::{prelude::*, *};

/// Preferred width of the root `+` menu: wide enough for two-line shortcut
/// previews and action pills while shrinking to fit narrow panes.
pub(super) const ROOT_WIDTH: f32 = 360.;

/// Path markers used by shortcuts that delegate to a Markdown prompt file
/// under Sheprd's prompts directory (default `~/.config/sheprd/prompts/`,
/// custom `$XDG_CONFIG_HOME/sheprd/prompts/`, or Windows `%APPDATA%\sheprd\prompts\`).
const PROMPT_PATH_MARKERS: [&str; 2] = ["sheprd/prompts/", "sheprd\\prompts\\"];

/// Extracts the prompt filename (e.g. `review.md`) when `text` references a
/// Markdown prompt file in Sheprd's prompts directory.
pub(super) fn prompt_file_badge(text: &str) -> Option<&str> {
    for marker in PROMPT_PATH_MARKERS {
        if let Some((_, rest)) = text.split_once(marker)
            && let Some(candidate) = plain_markdown_file(rest)
        {
            return Some(candidate);
        }
    }
    if text.contains("sheprd/prompts") || text.contains("sheprd\\prompts") {
        for token in text.split_whitespace() {
            if let Some(candidate) = plain_markdown_file(token) {
                return Some(candidate);
            }
        }
    }
    None
}

fn plain_markdown_file(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_start_matches(['`', '"', '\'', '(']);
    let candidate = trimmed
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '"' | '\'' | '`'))
        .next()?
        .trim_end_matches('.');
    let lower = candidate.to_ascii_lowercase();
    if !candidate.is_empty()
        && !candidate.contains('/')
        && !candidate.contains('\\')
        && (lower.ends_with(".md") || lower.ends_with(".markdown"))
    {
        Some(candidate)
    } else {
        None
    }
}

fn mode_colors(theme: &Theme, sends: bool) -> (u32, u32, u32) {
    let accent = if sends {
        theme.palette[2]
    } else {
        theme.primary()
    };
    (
        mix(theme.surface, accent, 14),
        mix(theme.surface, accent, 32),
        theme.ink(accent),
    )
}

/// Heading row above the root `+` menu's shortcuts: "Text shortcuts" on the
/// left, and a send-vs-insert mode badge on the right.
pub(super) fn shortcuts_heading(
    theme: &Theme,
    small: Pixels,
    sends_shortcut: bool,
) -> Stateful<Div> {
    let (bg, border, ink) = mode_colors(theme, sends_shortcut);
    let mode = if sends_shortcut {
        fl!("chat-shortcuts-mode-send")
    } else {
        fl!("chat-shortcuts-mode-insert")
    };
    let pill_size = (small - px(1.)).max(px(10.));
    div()
        .id("chat-shortcuts-heading")
        .debug_selector(|| "chat-shortcuts-heading".into())
        .role(Role::Heading)
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .px(px(8.))
        .pt(px(4.))
        .pb(px(3.))
        .child(
            div()
                .truncate()
                .text_size(small - px(1.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.subtext()))
                .child(title(Category::Shortcuts)),
        )
        .child(
            div()
                .debug_selector(|| "chat-shortcuts-mode".into())
                .flex_none()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(corners::SMALL))
                .bg(rgb(bg))
                .border_1()
                .border_color(rgb(border))
                .text_size(pill_size)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ink))
                .child(mode),
        )
}

/// Pinned footer hint at the bottom of the root `+` menu explaining how
/// secondary-clicking stages shortcuts into the draft.
pub(super) fn root_hint_footer(theme: &Theme, small: Pixels, sends_shortcut: bool) -> Div {
    let hint = match (sends_shortcut, cfg!(target_os = "macos")) {
        (true, true) => fl!("chat-shortcuts-root-hint-send-macos"),
        (true, false) => fl!("chat-shortcuts-root-hint-send"),
        (false, true) => fl!("chat-shortcuts-root-hint-insert-macos"),
        (false, false) => fl!("chat-shortcuts-root-hint-insert"),
    };
    div()
        .debug_selector(|| "chat-shortcuts-root-hint".into())
        .flex_none()
        .mt(px(4.))
        .pt(px(4.))
        .px(px(8.))
        .pb(px(2.))
        .border_t_1()
        .border_color(rgb(theme.active))
        .text_size((small - px(0.5)).max(px(10.)))
        .text_color(rgb(theme.muted))
        .truncate()
        .child(hint)
}

impl SheprdWindow {
    /// One text shortcut inside the root `+` menu: title + optional prompt-file
    /// chip + Send/Insert pill on hover/selection, with a 1-line truncated
    /// preview of the prompt underneath when the shortcut has a title.
    pub(super) fn root_shortcut_row(
        &self,
        chat: &ChatPane,
        row: Completion<'_>,
        meta: PaletteRow,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Completion::Shortcut(shortcut) = row else {
            return self.palette_row(chat, row, meta, cx);
        };
        let PaletteRow {
            index,
            number,
            selected,
            sends_shortcut,
            ..
        } = meta;
        let theme = &self.theme;
        let small = self.chat_small_text();
        let pane = chat.target.pane_id.clone();
        let hover_pane = pane.clone();
        let staged = chat
            .pending_shortcut_uses
            .iter()
            .filter(|id| **id == shortcut.id)
            .count();
        let label = shortcut.label();
        let detail = if shortcut.title.is_empty() {
            String::new()
        } else {
            one_line(&shortcut.text)
        };
        let prompt_file = prompt_file_badge(&shortcut.text).map(str::to_owned);
        let hint = SharedString::from(safe_text(
            &if detail.is_empty() {
                label.clone()
            } else {
                format!("{label}  {detail}")
            },
            400,
        ));
        let (foreground, surface) = (theme.foreground, theme.surface);
        let (action_bg, action_border, action_ink) = mode_colors(theme, sends_shortcut);
        let pill_size = (small - px(1.)).max(px(10.));
        let action_label = if sends_shortcut {
            fl!("chat-shortcuts-action-send")
        } else {
            fl!("chat-shortcuts-action-insert")
        };
        let two_line = !detail.is_empty();
        let mark = shortcut_mark("chat-shortcut", number, shortcut.pinned, theme);

        let top_line = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(safe_text(&label, 100)),
                    )
                    .when_some(prompt_file, |line, file| {
                        line.child(
                            div()
                                .debug_selector(move || format!("chat-shortcut-file-{number}"))
                                .flex_none()
                                .px(px(4.))
                                .rounded(px(corners::SMALL))
                                .bg(rgb(theme.background))
                                .border_1()
                                .border_color(rgb(theme.active))
                                .text_size(pill_size)
                                .text_color(rgb(theme.subtext()))
                                .child(safe_text(&file, 40)),
                        )
                    }),
            )
            .when(staged > 0, |line| {
                line.child(
                    div()
                        .debug_selector(move || format!("chat-shortcut-staged-{number}"))
                        .flex_none()
                        .text_size(small)
                        .text_color(rgb(theme.subtext()))
                        .child(if staged > 1 {
                            format!("✓ ×{staged}")
                        } else {
                            "✓".into()
                        }),
                )
            })
            .when(selected, |line| {
                line.child(
                    div()
                        .debug_selector(move || format!("chat-shortcut-action-{number}"))
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(corners::SMALL))
                        .bg(rgb(action_bg))
                        .border_1()
                        .border_color(rgb(action_border))
                        .text_size(pill_size)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(action_ink))
                        .child(action_label),
                )
            });

        div()
            .id(("chat-root-shortcut", index))
            .debug_selector(move || format!("chat-shortcut-{number}"))
            .role(Role::MenuItem)
            .flex_none()
            .flex()
            .gap(px(8.))
            .min_w_0()
            .px(px(8.))
            .when(two_line, |row| row.items_start().py(px(6.)))
            .when(!two_line, |row| row.items_center().h(small + px(15.)))
            .rounded(px(corners::SMALL))
            .cursor_pointer()
            .hover(|row| row.bg(rgb(theme.active)))
            .when(selected, |row| row.bg(rgb(theme.active)))
            .tooltip(move |_, cx| {
                cx.new(|_| crate::menu::SettingsHint {
                    text: hint.clone(),
                    foreground,
                    surface,
                })
                .into()
            })
            .child(
                div()
                    .flex_none()
                    .when(two_line, |m| m.mt(px(2.)))
                    .child(mark),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(top_line)
                    .when(two_line, |body| {
                        body.child(
                            div()
                                .debug_selector(move || format!("chat-shortcut-preview-{number}"))
                                .min_w_0()
                                .truncate()
                                .text_size(small)
                                .line_height(small + px(4.))
                                .text_color(rgb(theme.subtext()))
                                .child(safe_text(&detail, 200)),
                        )
                    }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    if !window.last_input_was_keyboard() {
                        this.hover_chat_palette_root(
                            &hover_pane,
                            RootItem::Shortcut(index),
                            event.position,
                            window,
                            cx,
                        );
                    }
                }),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.pick_palette_choice(
                    &pane,
                    Pick::Root(index),
                    crate::keymap::secondary(&event.modifiers()),
                    window,
                    cx,
                );
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::prompt_file_badge;

    #[test]
    fn prompt_file_badge_extracts_markdown_filename_only() {
        assert_eq!(
            prompt_file_badge("Read and follow ~/.config/sheprd/prompts/review.md to review."),
            Some("review.md")
        );
        assert_eq!(
            prompt_file_badge("Read and follow /opt/xdg/sheprd/prompts/security-review.md."),
            Some("security-review.md")
        );
        assert_eq!(
            prompt_file_badge(r"Read %APPDATA%\sheprd\prompts\arch.markdown"),
            Some("arch.markdown")
        );
        assert_eq!(
            prompt_file_badge(
                "Read and follow review.md from Sheprd's prompts folder ($XDG_CONFIG_HOME/sheprd/prompts)."
            ),
            Some("review.md")
        );
        assert_eq!(prompt_file_badge("Proceed with anything left."), None);
        assert_eq!(
            prompt_file_badge("Read ~/.config/sheprd/prompts/sub/a.md"),
            None
        );
        assert_eq!(
            prompt_file_badge("Read ~/.config/sheprd/prompts/notes.txt"),
            None
        );
    }
}
