//! The long-form editor the composer grows into: Write and Preview tabs,
//! the Markdown toolbar, the draft's save state, the field filling the
//! card, its word count, and the composer's own controls underneath.

use super::{super::chats::ChatPane, layout::ComposerParts};
use crate::chat::{drafts::Kept, long_form::format::Mark};
use crate::i18n::fl;
use crate::{SheprdWindow, config::corners, release_notes};
use gpui::{prelude::*, *};

/// What a toolbar button shows: a short glyph or an icon, and its name.
fn face(mark: Mark) -> (Option<&'static str>, Option<&'static str>, String) {
    match mark {
        Mark::Heading => (Some("H"), None, fl!("chat-long-form-heading")),
        Mark::Bold => (Some("B"), None, fl!("chat-long-form-bold")),
        Mark::Italic => (Some("I"), None, fl!("chat-long-form-italic")),
        Mark::Code => (Some("</>"), None, fl!("chat-long-form-code")),
        Mark::Bullet => (Some("•"), None, fl!("chat-long-form-bullets")),
        Mark::Numbered => (Some("1."), None, fl!("chat-long-form-numbers")),
        Mark::Link => (None, Some("icons/link.svg"), fl!("chat-long-form-link")),
        Mark::CodeBlock => (
            None,
            Some("icons/code.svg"),
            fl!("chat-long-form-code-block"),
        ),
    }
}

fn selector(mark: Mark) -> &'static str {
    match mark {
        Mark::Heading => "chat-long-form-heading",
        Mark::Bold => "chat-long-form-bold",
        Mark::Italic => "chat-long-form-italic",
        Mark::Code => "chat-long-form-code",
        Mark::Bullet => "chat-long-form-bullets",
        Mark::Numbered => "chat-long-form-numbers",
        Mark::Link => "chat-long-form-link",
        Mark::CodeBlock => "chat-long-form-code-block",
    }
}

impl SheprdWindow {
    /// The composer's button that grows it into the long-form editor, or
    /// folds the editor back.
    pub(super) fn render_chat_long_form_button(
        &self,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let open = chat.long_form.open;
        let pane_id = chat.target.pane_id.clone();
        let (path, hint) = if open {
            ("icons/window-restore.svg", fl!("chat-long-form-collapse"))
        } else {
            ("icons/window-maximize.svg", fl!("chat-long-form-expand"))
        };
        self.chat_composer_action("chat-long-form", path, theme.subtext())
            .aria_label(SharedString::from(hint.clone()))
            .tooltip(self.chat_hint(hint))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.toggle_chat_long_form(&pane_id, window, cx);
            }))
    }

    fn chat_hint(&self, hint: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let hint = SharedString::from(hint);
        let (foreground, surface) = (self.theme.foreground, self.theme.surface);
        move |_, cx| {
            cx.new(|_| crate::menu::SettingsHint {
                text: hint.clone(),
                foreground,
                surface,
            })
            .into()
        }
    }

    /// The composer as the long-form editor, filling the height it is given.
    pub(super) fn render_chat_long_form(
        &self,
        chat: &ChatPane,
        parts: ComposerParts,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        let long_form = &chat.long_form;
        let pane_id = chat.target.pane_id.clone();
        let tab = |id: &'static str, label: String, on: bool, preview: bool| {
            let pane_id = pane_id.clone();
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px(px(8.))
                .py(px(2.))
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .when(on, |tab| {
                    tab.bg(rgb(theme.active)).text_color(rgb(theme.foreground))
                })
                .when(!on, |tab| {
                    tab.text_color(rgb(theme.muted))
                        .hover(|tab| tab.text_color(rgb(theme.foreground)))
                })
                .child(label)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.set_chat_long_form_preview(&pane_id, preview, window, cx);
                }))
        };
        let tools = Mark::ALL.into_iter().map(|mark| {
            let (glyph, icon, hint) = face(mark);
            let id = selector(mark);
            let pane_id = pane_id.clone();
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .min_w(px(26.))
                .h(px(22.))
                .px(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(corners::SMALL))
                .cursor_pointer()
                .text_color(rgb(theme.subtext()))
                .hover(|tool| tool.bg(rgb(theme.active)))
                .aria_label(SharedString::from(hint.clone()))
                .tooltip(self.chat_hint(hint))
                .when(matches!(mark, Mark::Heading | Mark::Bold), |tool| {
                    tool.font_weight(FontWeight::BOLD)
                })
                .when(mark == Mark::Italic, |tool| tool.italic())
                .children(glyph)
                .children(icon.map(|path| {
                    svg()
                        .path(path)
                        .size(px(13.))
                        .text_color(rgb(theme.subtext()))
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.format_chat_long_form(&pane_id, mark, window, cx);
                }))
        });
        let status = (long_form.words > 0).then(|| {
            let (icon, ink, label) = match long_form.kept {
                Kept::Saving => (None, theme.muted, fl!("chat-long-form-saving")),
                Kept::Saved => (
                    Some("icons/check.svg"),
                    theme.muted,
                    fl!("chat-long-form-saved"),
                ),
                Kept::Partly => (
                    Some("icons/error.svg"),
                    theme.ink(theme.palette[3]),
                    fl!("chat-long-form-partly"),
                ),
                Kept::Not => (
                    Some("icons/error.svg"),
                    theme.ink(theme.palette[1]),
                    fl!("chat-long-form-not-saved"),
                ),
            };
            let mark = if long_form.kept == Kept::Saved {
                theme.ink(theme.palette[2])
            } else {
                ink
            };
            div()
                .debug_selector(|| "chat-long-form-status".into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(small)
                .text_color(rgb(ink))
                .children(icon.map(|path| svg().path(path).size(px(11.)).text_color(rgb(mark))))
                .child(label)
        });
        // Too narrow for everything on one line, the buttons wrap onto more
        // lines and the save state onto its own, so every button stays.
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .pb(px(8.))
            .border_b_1()
            .border_color(rgb(theme.active))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(px(2.))
                    .child(tab(
                        "chat-long-form-write",
                        fl!("chat-long-form-write"),
                        !long_form.preview,
                        false,
                    ))
                    .child(tab(
                        "chat-long-form-preview",
                        fl!("chat-long-form-preview"),
                        long_form.preview,
                        true,
                    )),
            )
            .child(
                div()
                    .debug_selector(|| "chat-long-form-toolbar".into())
                    .flex_1()
                    .min_w(px(56.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(2.))
                    .children(tools),
            )
            .children(status);
        let body = if long_form.preview {
            let text = chat
                .composer
                .as_ref()
                .map(|input| input.read(cx).text().to_owned())
                .unwrap_or_default();
            let lines = long_form.preview(&text);
            div()
                .id("chat-long-form-rendered")
                .debug_selector(|| "chat-long-form-rendered".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .map(|body| {
                    if lines.is_empty() {
                        body.text_color(rgb(theme.muted))
                            .child(fl!("chat-long-form-empty"))
                    } else {
                        body.child(release_notes::render(
                            "chat-long-form-rendered",
                            &lines,
                            theme,
                            &self.config.terminal,
                        ))
                    }
                })
        } else {
            div()
                .id("chat-long-form-field")
                .debug_selector(|| "chat-long-form-field".into())
                .flex_1()
                .min_h_0()
                .children(chat.composer.clone())
        };
        let words = div()
            .debug_selector(|| "chat-long-form-words".into())
            .flex()
            .justify_end()
            .text_size(small)
            .text_color(rgb(theme.muted))
            .child(fl!("chat-long-form-words", count = long_form.words));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(parts.attach)
            .child(parts.shortcuts)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .overflow_hidden()
                    .children(parts.settings),
            )
            .children(parts.usage)
            .child(parts.send);
        div()
            .debug_selector(|| "chat-long-form-editor".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(corners::PANEL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.surface))
            .child(header)
            .children(parts.chips)
            .child(body)
            .child(words)
            .child(controls)
    }
}
