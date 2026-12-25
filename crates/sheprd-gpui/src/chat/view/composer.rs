//! The composer's parts: the files to send, the draft's prompt field,
//! the session's settings, context use, and the send button, which the
//! chat's layout arranges. The settings' menus open above them.

use super::{
    super::chats::{ChatPane, SendButton},
    Hues,
    layout::{ComposerParts, layout_for},
};
use crate::i18n::{Localize, fl};
use crate::{SheprdWindow, config::corners, notifications::safe_text};
use gpui::{prelude::*, *};
use sheprd_chat_protocol::Command;

fn extra_draft_height(chat: &ChatPane, cx: &App) -> Pixels {
    chat.composer
        .as_ref()
        .filter(|_| !chat.long_form.open)
        .map_or(px(0.), |input| {
            let input = input.read(cx);
            let line = px(input.line_height());
            let measured = input.rendered_height().unwrap_or(line);
            let lines = input.text().split('\n').count().clamp(1, 8) as f32;
            measured.max(line * lines).max(line) - line
        })
}

/// Maximum height for a composer popover. When `below` is true (welcome view),
/// the footer overlay's `max_h_full` constrains the frame to the exact space
/// remaining below the composer regardless of draft growth, so only `cap` is
/// applied here. Above a docked composer, subtract any extra multiline draft
/// height so the popover stays beneath the chat header.
pub(super) fn popover_max_height(
    chat: &ChatPane,
    below: bool,
    height: Pixels,
    cap: Pixels,
    cx: &App,
) -> Pixels {
    if below {
        return cap;
    }
    let available = (height - px(160.) - extra_draft_height(chat, cx)).max(px(96.));
    available.min(cap)
}

/// Maximum height for a deferred submenu that paints outside the welcome footer
/// overlay and therefore cannot inherit its `max_h_full` constraint.
pub(super) fn submenu_max_height(
    chat: &ChatPane,
    below: bool,
    height: Pixels,
    cap: Pixels,
    cx: &App,
) -> Pixels {
    let spare = height - px(160.) - extra_draft_height(chat, cx);
    let available = if below {
        (spare * 0.5).max(px(96.))
    } else {
        spare.max(px(96.))
    };
    available.min(cap)
}
impl SheprdWindow {
    /// Scope the Edit menu and shortcuts to the field, including when
    /// expanded. The transcript, search boxes and terminal keep their keys.
    fn composer_field<E: ParentElement + InteractiveElement + IntoElement>(
        field: E,
        chat: &ChatPane,
        cx: &mut Context<Self>,
    ) -> E {
        let Some(input) = &chat.composer else {
            return field;
        };
        let undo = chat.target.pane_id.clone();
        let redo = undo.clone();
        let keys = undo.clone();
        field
            .child(input.clone())
            .when(input.read(cx).can_restore(false), |field| {
                field.on_action(cx.listener(move |this, _: &crate::actions::Undo, _, cx| {
                    this.restore_composer(&undo, false, cx);
                }))
            })
            .when(input.read(cx).can_restore(true), |field| {
                field.on_action(cx.listener(move |this, _: &crate::actions::Redo, _, cx| {
                    this.restore_composer(&redo, true, cx);
                }))
            })
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                let modifiers = Modifiers {
                    shift: false,
                    ..key.modifiers
                };
                if key.key == "z"
                    && crate::actions::edit_modifiers(modifiers)
                    && this.restore_composer(&keys, key.modifiers.shift, cx)
                {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
    }

    fn restore_composer(&mut self, pane_id: &str, redo: bool, cx: &mut Context<Self>) -> bool {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return false;
        };
        let Some(input) = &pane.composer else {
            return false;
        };
        if input.read(cx).is_composing() {
            return false;
        }
        // Even an empty history owns Ctrl-Z while this field has focus.
        if !input.read(cx).can_restore(redo) {
            return true;
        }
        pane.history.stop();
        input.update(cx, |input, cx| {
            input.restore(redo, &mut pane.attachments, cx)
        });
        pane.send = pane.send_button(input.read(cx).text());
        self.redraw_terminal(cx);
        cx.notify();
        true
    }

    /// An icon-only action beside the composer settings.
    pub(in crate::chat) fn chat_composer_action(
        &self,
        id: &'static str,
        path: &'static str,
        ink: u32,
    ) -> Stateful<Div> {
        let icon_size = self.chat_small_text();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .flex_none()
            .size((icon_size + px(8.)).max(px(26.)))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|button| button.bg(rgb(self.theme.active)))
            .child(
                svg()
                    .debug_selector(move || format!("{id}-icon"))
                    .path(path)
                    .size(icon_size)
                    .text_color(rgb(ink)),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// Human-readable destination label for a remote chat route, preferring the
    /// saved endpoint's display name over raw SSH/relay targets.
    pub(in crate::chat) fn chat_host_label(&self, route: &super::super::Route) -> Option<String> {
        match route {
            super::super::Route::Ssh(host) => {
                let label = self
                    .endpoints
                    .iter()
                    .find_map(|endpoint| match &endpoint.connection.target {
                        sheprd_client::ConnectTarget::Ssh { target, .. } if target == host => {
                            let label = endpoint.label.trim();
                            (!label.is_empty()).then_some(label)
                        }
                        _ => None,
                    })
                    .unwrap_or(host.as_str());
                Some(safe_text(label, 80))
            }
            super::super::Route::Local => None,
            route @ super::super::Route::Remote(_) => {
                Some(safe_text(route.remote_name().unwrap_or_default(), 80))
            }
        }
    }

    pub(super) fn render_chat_composer(
        &self,
        chat: &ChatPane,
        docking: Option<f32>,
        height: Pixels,
        long_form_shown: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = &self.theme;
        let hues = Hues::of(theme);
        let transcript = chat.session.transcript();
        let pane_id = chat.target.pane_id.clone();
        if transcript.read_only {
            return div()
                .debug_selector(|| "chat-read-only".into())
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .p(px(12.))
                .text_size(self.chat_small_text())
                .text_color(rgb(theme.subtext()))
                .child(fl!("chat-read-only-hint"))
                .child(
                    div()
                        .id("chat-reply-terminal")
                        .debug_selector(|| "chat-reply-terminal".into())
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(corners::CONTROL))
                        .border_1()
                        .border_color(rgb(theme.active))
                        .bg(rgb(theme.surface))
                        .text_color(rgb(super::text_ink(theme.foreground, theme.surface)))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|button| button.border_color(rgb(theme.primary())))
                        .child(svg().path("icons/terminal.svg").size(px(13.)))
                        .child(fl!("chat-reply-in-terminal"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.set_chat_raw(&pane_id, true, window, cx);
                        })),
                );
        }
        let problem = chat.error.clone().or_else(|| {
            chat.session
                .rejection()
                .map(|rejection| rejection.localize())
        });
        let small = px((self.chat_text_size() - 2.).max(10.));
        let round = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let attach = {
            let pane_id = pane_id.clone();
            self.chat_composer_action("chat-attach", "icons/plus.svg", theme.subtext())
                .aria_label(fl!("chat-shortcuts-palette-tools"))
                .when(chat.shortcuts.is_open(), |button| {
                    button.bg(rgb(theme.active))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.toggle_chat_shortcuts(&pane_id, window, cx);
                }))
        };
        // On this machine only a pasted picture or text is ever pending.
        let host = self.chat_host_label(&chat.target.route);
        // Dropped files show as chips of their own; what is left is a
        // picture or text still being saved.
        let uploads = self.render_chat_uploads(chat, small, cx);
        let upload_status = host
            .as_deref()
            .and_then(|host| self.render_chat_upload_status(chat, host))
            .map(|status| status.text_size(small));
        let pending = chat.uploading.saturating_sub(uploads.len());
        let copying = (pending > 0).then(|| {
            let label = match &host {
                Some(host) => fl!("chat-copying-files", count = pending, host = host.clone()),
                None => fl!("chat-preparing-pictures", count = pending),
            };
            div()
                .debug_selector(|| "chat-uploading".into())
                .flex()
                .items_center()
                .px(px(8.))
                .h(px(24.))
                .rounded(px(corners::CONTROL))
                .bg(rgb(theme.active))
                .text_size(small)
                .text_color(rgb(theme.subtext()))
                .child(label)
        });
        let shown = !chat.attachments.is_empty()
            || copying.is_some()
            || !uploads.is_empty()
            || upload_status.is_some();
        let chips = shown.then(|| {
            div()
                .debug_selector(|| "chat-attachments".into())
                .flex()
                .flex_col()
                .gap(px(6.))
                .px(px(10.))
                .pt(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .children(copying)
                        .children(uploads)
                        .children(chat.attachments.iter().enumerate().map(|(index, path)| {
                            let name = path
                                .file_name()
                                .map_or_else(
                                    || path.to_string_lossy(),
                                    |name| name.to_string_lossy(),
                                )
                                .into_owned();
                            let icon = if crate::upload_chips::is_picture(&name) {
                                "icons/zoom.svg"
                            } else {
                                "icons/file.svg"
                            };
                            let pane_id = pane_id.clone();
                            div()
                                .debug_selector(move || format!("chat-attachment-{index}"))
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .pl(px(8.))
                                .pr(px(2.))
                                .h(px(24.))
                                .max_w(px(260.))
                                .rounded(px(corners::CONTROL))
                                .bg(rgb(theme.active))
                                .text_size(small)
                                .child(
                                    svg()
                                        .flex_none()
                                        .path(icon)
                                        .size(px(11.))
                                        .text_color(rgb(theme.subtext())),
                                )
                                .child(div().min_w_0().truncate().child(name))
                                .child(
                                    div()
                                        .id(("chat-detach", index))
                                        .debug_selector(move || format!("chat-detach-{index}"))
                                        .flex_none()
                                        .size(px(18.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(corners::SMALL))
                                        .cursor_pointer()
                                        .hover(|button| button.bg(rgb(theme.background)))
                                        .child(
                                            svg()
                                                .path("icons/close.svg")
                                                .size(px(9.))
                                                .text_color(rgb(theme.subtext())),
                                        )
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(
                                            move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.detach_chat_file(&pane_id, index, cx);
                                            },
                                        )),
                                )
                        })),
                )
                .children(upload_status)
        });
        // As in the phone app: Stop while the agent works and nothing is
        // written, Send once something is, and Send greyed out otherwise.
        let send = match chat.send {
            SendButton::Stop => {
                let pane_id = pane_id.clone();
                let fill = hues.red;
                round("chat-stop")
                    .bg(rgb(fill))
                    .child(
                        div()
                            .size(px(10.))
                            .rounded(px(2.))
                            .bg(rgb(theme.text_on(fill))),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.chat_send(&pane_id, Command::Cancel, cx);
                    }))
            }
            SendButton::Send | SendButton::Off => {
                let on = chat.send == SendButton::Send;
                let pane_id = pane_id.clone();
                let fill = if on { theme.primary() } else { theme.active };
                round("chat-send")
                    .bg(rgb(fill))
                    .when(!on, |button| button.cursor_default())
                    .child(
                        svg()
                            .path("icons/arrow-up.svg")
                            .size(px(12.))
                            .text_color(rgb(if on { theme.text_on(fill) } else { theme.muted })),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        if on {
                            this.submit_chat_draft(&pane_id, window, cx);
                        }
                    }))
            }
        };
        // Voice mode and dictation open beside the round button, as on the
        // phone. Keep the subtle icon triggers compact so narrow panes retain
        // room to scroll settings beside context usage.
        let compact_action = |button: Stateful<Div>| {
            button
                .w((self.chat_small_text() + px(10.)).max(px(22.)))
                .rounded(px(corners::CONTROL))
        };
        let send = div()
            .id("chat-send-row")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .child(compact_action(self.render_chat_long_form_button(chat, cx)))
                    .when(
                        transcript.status.accepts_prompts() && crate::voice::setup::configured(cx),
                        |row| {
                            let hint = self.chat_hint(chat.dictation.label());
                            row.child(
                                compact_action(self.render_chat_dictation_button(chat, cx))
                                    .tooltip(hint),
                            )
                            .child(compact_action(self.render_chat_voice_button(chat, cx)))
                        },
                    ),
            )
            .child(send);
        let long_form = long_form_shown > 0.;
        let draft = div()
            // MultilineInput consumes the press to place its caret. Activate
            // the pane before that, without intercepting selection or dragging.
            .capture_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.focus_chat_surface(&pane_id, cx);
                }
            }))
            .when(!long_form, |draft| {
                draft
                    .relative()
                    .debug_selector(|| "chat-composer".into())
                    .min_h(px(self.chat_text_size() * 1.6))
                    .flex()
                    .items_center()
                    .child(super::long_form::measure_height(
                        chat.long_form.collapsed_field_height(),
                    ))
            })
            .map(|field| Self::composer_field(field, chat, cx));
        let settings = self
            .render_chat_settings_buttons(chat, cx)
            .into_iter()
            .map(IntoElement::into_any_element)
            .chain(
                (!super::settings::agent_bypasses(transcript))
                    .then(|| self.render_chat_auto_accept(chat, cx).into_any_element()),
            )
            .collect();
        let parts = ComposerParts {
            chips,
            draft,
            attach,
            drafts: self.render_chat_drafts_button(chat, cx),
            settings,
            usage: self.render_chat_usage(chat),
            send,
            place: transcript
                .session
                .as_ref()
                .and_then(|session| session.cwd.as_deref())
                .map(|cwd| safe_text(cwd, 300)),
            commands: self
                .keymap()
                .shortcuts(sheprd_commands::Command::Palette)
                .next()
                .map(|shortcut| {
                    div()
                        .flex()
                        .gap(px(5.))
                        .child(
                            div()
                                .text_color(rgb(theme.foreground))
                                .child(shortcut.to_owned()),
                        )
                        .child(fl!("chat-status-commands"))
                }),
        };
        let position = if chat.shows_home() {
            0.
        } else {
            docking.unwrap_or(1.)
        };
        let card = if long_form {
            self.render_chat_long_form(chat, parts, long_form_shown, cx)
        } else {
            layout_for(self.config.chat.layout).composer(parts, &self.chat_look())
        };
        div()
            .relative()
            .flex_none()
            // The long-form editor takes the height the transcript gives up.
            .when(long_form, |composer| composer.flex_1().min_h_0())
            .flex()
            .flex_col()
            .gap(px(6.))
            .px(px(12.))
            .pt(px(8.))
            .pb(px(4. + 12. * position))
            .when(!long_form, |composer| {
                composer.child(super::long_form::measure_height(
                    chat.long_form.collapsed_height(),
                ))
            })
            .when(long_form_shown >= 1., |composer| {
                composer.child(super::long_form::measure_height(
                    chat.long_form.expanded_height(),
                ))
            })
            .children(problem.map(|problem| {
                div()
                    .debug_selector(|| "chat-problem".into())
                    .text_size(small)
                    .text_color(rgb(hues.red))
                    .child(problem)
            }))
            .children(self.render_chat_agent_advice(chat, small, cx))
            .children(self.render_chat_model_advice(chat, small, cx))
            .children(self.render_chat_automation_strip(chat, cx))
            .children(self.render_chat_autopilot(chat, cx))
            .children(self.render_chat_next_steps(chat, cx))
            .children(self.render_chat_dictation_status(chat, cx))
            .child(card)
            .children(self.render_chat_credit(chat, cx))
            .when(!(chat.shows_home() && !long_form), |composer| {
                composer.children(self.render_chat_composer_popovers(chat, false, height, cx))
            })
    }

    /// Popovers anchored to the composer: above it once the conversation
    /// begins (or in long-form editing), and beneath it in the welcome footer's
    /// overlay layer so they paint above the footer without moving the input.
    pub(super) fn render_chat_composer_popovers(
        &self,
        chat: &ChatPane,
        below: bool,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut popovers = Vec::new();
        if let Some(menu) = chat.menu.clone().filter(|menu| {
            !matches!(
                menu,
                super::super::chats::Menu::HomeHosts
                    | super::super::chats::Menu::HomeModes
                    | super::super::chats::Menu::Shortcuts
                    | super::super::chats::Menu::Drafts
                    | super::super::chats::Menu::Automations
                    | super::super::chats::Menu::Resume
                    | super::super::chats::Menu::Suggestions(_)
            )
        }) {
            popovers.push(self.render_chat_menu(chat, &menu, below, height, cx));
        }
        popovers.extend(self.render_chat_palette(chat, below, height, cx));
        popovers.extend(self.render_chat_drafts(chat, below, height, cx));
        popovers.extend(self.render_chat_picker(chat, below, height, cx));
        popovers.extend(self.render_chat_automations(chat, below, height, cx));
        popovers
    }
}
