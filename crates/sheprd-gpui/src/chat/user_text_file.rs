//! Long user messages in the desktop transcript. Paste boundaries aren't part
//! of the wire format. Project the stored prompt, including in older chats,
//! and materialize a local text file only when the reader opens it.

use super::selection::{Cell, Region};
use crate::{
    SheprdWindow,
    config::{chat::LongText, corners},
    fonts::StyledFont,
    i18n::fl,
    notifications::safe_text,
    window::Flash,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gpui::{prelude::*, *};
use sha2::{Digest, Sha256};
use sheprd_chat_protocol::{EntryId, assist::typed};
use std::{
    cell::OnceCell,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

const FILENAME: &str = "Message.txt"; // i18n: data
/// Characters of the first line shown above the card.
const PREVIEW_CHARS: usize = 100;
/// Lines the card unfolds in place; opening the file shows the rest.
const SHOWN_LINES: usize = 40;
/// Characters kept of each unfolded line.
const LINE_CHARS: usize = 500;
/// Rows the folded excerpt wraps to.
const FOLDED_ROWS: usize = 2;
/// Where the excerpt's text sits in the selection document, between the
/// preview line and the attachments.
pub(super) const EXCERPT: Region = Region::Body(2);

#[derive(Debug)]
pub(crate) struct UserTextFile {
    pub(super) attachments: String,
    pub(super) preview: String,
    /// What follows the preview, up to [`SHOWN_LINES`] lines.
    pub(super) excerpt: Vec<SharedString>,
    /// The first non-blank excerpt lines, enough to fill the folded rows.
    pub(super) folded: String,
    /// The lines after the excerpt, which only the file shows.
    hidden: usize,
    lines: usize,
    text: Arc<str>,
    focus: OnceCell<FocusHandle>,
    toggle_focus: OnceCell<FocusHandle>,
}

/// A keyboard stop on a message card, in the order Tab visits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Open,
    Toggle,
}

impl UserTextFile {
    /// The prompt `shown` as a file, when what was typed of it meets `rule`.
    pub(super) fn from_prompt(shown: &str, files: usize, rule: LongText) -> Option<Self> {
        let text = typed(shown, files);
        // An update Sheprd sent folds to its news, and opens to its whole text.
        if !rule.matches(text) || sheprd_chat_protocol::Automatic::of(text).is_some() {
            return None;
        }
        let trimmed = text.trim_start();
        let first = trimmed.lines().next().unwrap_or_default();
        // The excerpt picks up after the preview, unless the preview cut it.
        let skip = usize::from(first.chars().nth(PREVIEW_CHARS).is_none());
        let mut rest = trimmed
            .lines()
            .skip(skip)
            .skip_while(|line| line.trim().is_empty());
        let excerpt: Vec<SharedString> =
            rest.by_ref().take(SHOWN_LINES).map(excerpt_line).collect();
        let folded = excerpt
            .iter()
            .map(|line| line.as_ref())
            .filter(|line| !line.trim().is_empty())
            .take(FOLDED_ROWS)
            .collect::<Vec<_>>()
            .join("\n");
        Some(Self {
            attachments: shown[text.len()..].trim_start_matches('\n').into(),
            preview: safe_text(first, PREVIEW_CHARS),
            excerpt,
            folded,
            hidden: rest.count(),
            lines: text.lines().count(),
            text: text.into(),
            focus: OnceCell::new(),
            toggle_focus: OnceCell::new(),
        })
    }

    /// The card's keyboard stops with their focus handles, in Tab order.
    fn stops(&self, cx: &mut App) -> Vec<(Stop, FocusHandle)> {
        let mut stops = vec![(
            Stop::Open,
            self.focus.get_or_init(|| cx.focus_handle()).clone(),
        )];
        if !self.excerpt.is_empty() {
            stops.push((
                Stop::Toggle,
                self.toggle_focus.get_or_init(|| cx.focus_handle()).clone(),
            ));
        }
        stops
    }
}

/// One line of the excerpt: tabs as spaces, cut to [`LINE_CHARS`].
fn excerpt_line(line: &str) -> SharedString {
    let line = line.replace('\t', "    ");
    let mut kept = safe_text(&line, LINE_CHARS);
    if line.chars().nth(LINE_CHARS).is_some() {
        kept.push('…');
    }
    kept.into()
}

// Publish a complete file, even on concurrent opens. Reuse the same working
// copy on subsequent clicks so opening it again preserves edits in the editor.
fn write(root: &Path, text: &str) -> io::Result<PathBuf> {
    let folder = root.join(URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes())));
    super::page::private_dir(&folder)?;
    let path = folder.join(FILENAME);
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(text.as_bytes())?;
    match file.persist_noclobber(&path) {
        Ok(_) => {}
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.error),
    }
    Ok(path)
}

impl SheprdWindow {
    pub(in crate::chat) fn render_user_text_file(
        &self,
        pane: &str,
        entry: EntryId,
        file: &UserTextFile,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(5.))
            .when(!file.preview.is_empty(), |row| {
                row.child(self.render_chat_text(
                    pane,
                    entry,
                    Region::Body(0),
                    Cell::default(),
                    file.preview.clone(),
                    cx,
                ))
            })
            .child(self.render_message_card(pane, entry, file, expanded, cx))
            .when(!file.attachments.is_empty(), |row| {
                row.child(self.render_chat_text(
                    pane,
                    entry,
                    Region::Body(1),
                    Cell::default(),
                    file.attachments.clone(),
                    cx,
                ))
            })
    }

    /// The message as a file: its name and size, an excerpt that unfolds in
    /// place, and a button that opens all of it.
    fn render_message_card(
        &self,
        pane: &str,
        entry: EntryId,
        file: &UserTextFile,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let small = self.chat_small_text();
        // Set like a tool's output, a step below the prose.
        let mono = self.chat_tool_text();
        let meta = format!(
            "{} · {}",
            crate::automations::bytes(file.text.len() as u64),
            fl!("chat-message-lines", count = file.lines)
        );
        let excerpt = div()
            .debug_selector(|| "chat-message-excerpt".into())
            .px(px(10.))
            .pt(px(7.))
            .min_w_0()
            .flex()
            .flex_col()
            .text_font(&self.config.terminal)
            .text_size(mono)
            .text_color(rgb(theme.foreground))
            .map(|excerpt| {
                if expanded {
                    excerpt.children(file.excerpt.iter().enumerate().map(|(row, line)| {
                        div()
                            .min_w_0()
                            .min_h(mono * 1.3)
                            .child(self.render_chat_text(
                                pane,
                                entry,
                                EXCERPT,
                                Cell::row(row),
                                line.clone(),
                                cx,
                            ))
                    }))
                } else {
                    excerpt.child(
                        div()
                            .min_w_0()
                            .text_ellipsis()
                            .line_clamp(FOLDED_ROWS)
                            .child(self.render_chat_text(
                                pane,
                                entry,
                                EXCERPT,
                                Cell::default(),
                                file.folded.clone(),
                                cx,
                            )),
                    )
                }
            });
        div()
            .debug_selector(|| "chat-message-card".into())
            .w(px(520.))
            .max_w_full()
            .min_w_0()
            .self_start()
            .rounded(px(corners::CONTROL))
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.active))
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .px(px(10.))
                    .py(px(5.))
                    .border_b_1()
                    .border_color(rgb(theme.active))
                    .text_size(small)
                    .child(crate::icons::icon("icons/file.svg", 13., theme.muted))
                    .child(div().flex_none().child(FILENAME))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.muted))
                            .child(meta),
                    )
                    .child(self.render_open_message(pane, entry, file, cx)),
            )
            .when(!file.excerpt.is_empty(), |card| {
                card.child(excerpt)
                    .when(expanded && file.hidden > 0, |card| {
                        card.child(
                            div()
                                .px(px(10.))
                                .pt(px(4.))
                                .text_size(small)
                                .text_color(rgb(theme.muted))
                                .child(fl!("chat-message-more-lines", count = file.hidden)),
                        )
                    })
                    .child(self.render_message_toggle(pane, entry, file, expanded, cx))
            })
    }

    /// Opens the whole message in the system's text editor. It is the
    /// card's first keyboard stop.
    fn render_open_message(
        &self,
        pane: &str,
        entry: EntryId,
        file: &UserTextFile,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let text = file.text.clone();
        let theme = &self.theme;
        let ring = rgb(theme.primary());
        let hover = crate::config::mix(theme.active, theme.foreground, 8);
        div()
            .id(("chat-open-message", entry.0))
            .debug_selector(|| "chat-open-message".into())
            .track_focus(file.focus.get_or_init(|| cx.focus_handle()))
            .tab_index(0)
            .focus_visible(move |style| style.border_color(ring))
            .role(Role::Button)
            .aria_label(fl!("chat-open-message-text"))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .py(px(2.))
            .rounded(px(corners::CONTROL))
            .border_1()
            .border_color(rgb(theme.active))
            .bg(rgb(theme.active))
            .text_color(rgb(theme.subtext()))
            .hover(move |el| el.bg(rgb(hover)))
            .cursor_pointer()
            .child(fl!("chat-file-open"))
            .child(crate::icons::icon(
                "icons/chevron-right.svg",
                11.,
                theme.subtext(),
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(self.message_stop_keys(pane, entry, Stop::Open, cx))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.open_user_text_file(text.clone(), cx);
            }))
    }

    /// Keys on a card's stop: Tab and Shift-Tab step through the stops in
    /// transcript order, and Escape returns to the chat.
    fn message_stop_keys(
        &self,
        pane: &str,
        entry: EntryId,
        stop: Stop,
        cx: &mut Context<Self>,
    ) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
        let pane = pane.to_owned();
        cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            // GPUI activates a focused click listener on Enter/Space key-up.
            // Keep its key-down away from the composer and terminal.
            cx.stop_propagation();
            if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                this.focus_chat(&pane, window, cx);
                window.prevent_default();
            } else if Self::message_tab(event) {
                this.step_message_file(
                    &pane,
                    Some((entry, stop)),
                    event.keystroke.modifiers.shift,
                    window,
                    cx,
                );
                window.prevent_default();
            }
        })
    }

    /// Unfolds the excerpt in place, or folds it back. It is the card's
    /// second keyboard stop.
    fn render_message_toggle(
        &self,
        pane: &str,
        entry: EntryId,
        file: &UserTextFile,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = &self.theme;
        let hover = theme.foreground;
        let ring = theme.active;
        let toggle_pane = pane.to_owned();
        let toggle = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(pane) = this.chats.pane_mut(&toggle_pane) {
                pane.toggle_expanded(entry);
            }
            cx.notify();
        };
        let row = div()
            .id(("chat-message-toggle", entry.0))
            .debug_selector(|| "chat-message-toggle".into())
            .track_focus(file.toggle_focus.get_or_init(|| cx.focus_handle()))
            .tab_index(0)
            .focus_visible(move |style| style.bg(rgb(ring)))
            .role(Role::Button)
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(10.))
            .pt(px(4.))
            .pb(px(6.))
            .text_size(self.chat_small_text())
            .text_color(rgb(theme.subtext()))
            .hover(move |el| el.text_color(rgb(hover)))
            .cursor_pointer()
            .child(crate::icons::icon(
                if expanded {
                    "icons/chevron-up.svg"
                } else {
                    "icons/chevron-down.svg"
                },
                11.,
                theme.subtext(),
            ))
            .child(if expanded {
                fl!("chat-message-show-less")
            } else {
                fl!("chat-message-show-more")
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(self.message_stop_keys(pane, entry, Stop::Toggle, cx));
        let click = toggle.clone();
        crate::accessibility::expandable(row, expanded, cx.entity().downgrade(), toggle).on_click(
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                click(this, window, cx);
            }),
        )
    }

    pub(super) fn message_tab(event: &KeyDownEvent) -> bool {
        let key = &event.keystroke;
        key.key == "tab" && (!key.modifiers.modified() || key.modifiers == Modifiers::shift())
    }

    /// Traverse the stops of the unfolded message cards in transcript order,
    /// then return to the input.
    pub(super) fn step_message_file(
        &mut self,
        pane_id: &str,
        current: Option<(EntryId, Stop)>,
        reverse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self.chats.pane(pane_id) else {
            return false;
        };
        let entries = &pane.session.transcript().entries;
        let start = pane
            .earlier()
            .filter(|fold| !fold.open)
            .map_or(0, |fold| fold.start);
        let stops: Vec<(usize, Stop, FocusHandle)> = (start..entries.len())
            .flat_map(|index| {
                let Some(body) = pane.prepared.body(entries[index].id) else {
                    return Vec::new();
                };
                let super::prepared::Body::UserTextFile(file) = &*body else {
                    return Vec::new();
                };
                file.stops(cx)
                    .into_iter()
                    .map(|(stop, focus)| (index, stop, focus))
                    .collect()
            })
            .collect();
        let at = current.and_then(|(id, stop)| {
            stops
                .iter()
                .position(|(index, at, _)| entries[*index].id == id && *at == stop)
        });
        let next = match (at, reverse) {
            (None, false) => stops.first(),
            (None, true) => stops.last(),
            (Some(at), false) => stops.get(at + 1),
            (Some(at), true) => at.checked_sub(1).and_then(|at| stops.get(at)),
        }
        .map(|(index, _, focus)| (*index, focus.clone()));
        if let Some((index, next)) = next {
            let viewport = pane.list.viewport_bounds();
            if !pane
                .list
                .bounds_for_item(index)
                .is_some_and(|row| row.top() >= viewport.top() && row.bottom() <= viewport.bottom())
            {
                self.go_to_chat_prompt(pane_id, index, cx);
            }
            window.focus(&next, cx);
        } else if current.is_some() {
            self.focus_chat(pane_id, window, cx);
        } else {
            return false;
        }
        true
    }

    fn open_user_text_file(&self, text: Arc<str>, cx: &mut Context<Self>) {
        let saved = cx.background_spawn(async move {
            let root = super::page::private_folder("messages")
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            write(&root, &text)
        });
        cx.spawn(async move |this, cx| {
            let result = saved.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(path) => this.open_in_system_app(path, cx),
                Err(error) => this.show_flash(
                    Flash::warning(fl!("chat-message-file-error", error = error.to_string())),
                    cx,
                ),
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
