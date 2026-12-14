//! Explicit in-window confirmation for results posted by local pages opened in
//! the system browser (`sheprd.send` over loopback HTTP).
//!
//! Nothing reaches an agent from the HTTP request itself: the user sees the
//! page's summary and optional JSON data in a Sheprd notice card that the page
//! cannot click or fake, and chooses whether to send it, copy it, or dismiss it.

use super::{
    Batch, Feedback, Location, annotate,
    loopback::{Loopback, PendingResult},
};
use crate::{
    SheprdWindow,
    control::{NotesTo, Target},
    i18n::fl,
    notifications::safe_text,
    remote::{DialogTone as Tone, dialog_button as button},
    window::{Flash, NoticeCard, chrome_focus::Region},
};
use gpui::{prelude::*, *};

const MAX_WIDTH: f32 = 420.;
const MAX_SUMMARY_DISPLAY: usize = 160;
const MAX_DATA_PREVIEW: usize = 200;

fn format_prompt(result: &PendingResult) -> String {
    let location = Location::Local {
        file: result.page.file.clone(),
    };
    let note = annotate::Note::sent(result.summary.clone(), result.data.clone());
    let reload = crate::control::reload_command();
    annotate::prompt_for_location(Some(&location), &[note], &[], &reload)
}

fn open_window_ids(cx: &App) -> Vec<u64> {
    crate::control::main_windows(cx)
        .into_iter()
        .map(|handle| handle.window_id().as_u64())
        .collect()
}

impl SheprdWindow {
    /// Syncs the window's theme to the loopback server, drains any newly posted
    /// `sheprd.send` results, and refreshes this window's cached confirmation
    /// card. Runs on every window tick.
    pub(super) fn poll_loopback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.has_global::<Loopback>() {
            if self.browser.loopback_result.take().is_some() {
                cx.notify();
            }
            return;
        }
        let theme = self.theme.clone();
        let arrived = cx.update_global::<Loopback, _>(|loopback, _| {
            loopback.set_theme(&theme);
            loopback.drain()
        });
        let ids = open_window_ids(cx);
        let my_id = window.window_handle().window_id().as_u64();
        let latest = cx
            .global::<Loopback>()
            .front_for(my_id, &ids)
            .map(|(result, count)| (result.clone(), count));
        let new_id = latest
            .as_ref()
            .map(|(result, _)| result.id)
            .filter(|id| self.browser.loopback_result.as_ref().map(|(r, _)| r.id) != Some(*id));
        if self.browser.loopback_result != latest {
            self.browser.loopback_result = latest;
            if new_id.is_some() && !window.is_window_active() {
                window.request_attention();
            }
            cx.notify();
        }
        if arrived {
            cx.refresh_windows();
        }
    }

    /// Notice card asking the user to confirm before a local page's `sheprd.send`
    /// result is delivered to its agent.
    pub(crate) fn page_result_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (result, count) = self.browser.loopback_result.as_ref()?;
        let id = result.id;
        let has_agent = result.page.recipient.is_some();
        let theme = &self.theme;
        let accent = theme.ink(theme.primary());
        let file_name = result
            .page
            .file
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| safe_text(name, 80))
            .unwrap_or_default();
        let title = if result.summary.is_empty() {
            fl!("browser-loopback-result-title-empty")
        } else {
            fl!(
                "browser-loopback-result-title",
                summary = safe_text(&result.summary, MAX_SUMMARY_DISPLAY)
            )
        };
        let data_preview =
            (!result.data.is_empty()).then(|| safe_text(&result.data, MAX_DATA_PREVIEW));
        let question = if has_agent {
            fl!("browser-loopback-result-question")
        } else {
            fl!("browser-loopback-result-no-agent")
        };
        let queued_badge =
            (*count > 1).then(|| fl!("browser-loopback-result-queued", count = *count));

        let send_button = has_agent.then(|| {
            let control = button(
                theme,
                "loopback-result-send",
                fl!("browser-loopback-result-send"),
                Tone::Primary,
                true,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.confirm_loopback_result(id, window, cx);
            }));
            self.chrome_stop(Region::Notices, control)
        });
        let copy_button = self.chrome_stop(
            Region::Notices,
            button(
                theme,
                "loopback-result-copy",
                fl!("browser-loopback-result-copy"),
                if has_agent {
                    Tone::Plain
                } else {
                    Tone::Primary
                },
                true,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.copy_loopback_result(id, window, cx);
            })),
        );
        let dismiss_button = self.chrome_stop(
            Region::Notices,
            button(
                theme,
                "loopback-result-dismiss",
                fl!("browser-loopback-result-dismiss"),
                Tone::Plain,
                true,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.dismiss_loopback_result(id, window, cx);
            })),
        );

        let card = div()
            .id("loopback-page-result")
            .debug_selector(|| "loopback-page-result".into())
            .min_w_0()
            .relative()
            .w_full()
            .max_w(px(MAX_WIDTH))
            .occlude()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(crate::config::corners::PANEL))
            .border_1()
            .border_color(rgb(accent))
            .bg(rgb(theme.surface))
            .text_color(rgb(theme.foreground))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .when(!file_name.is_empty() || queued_badge.is_some(), |card| {
                card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .text_color(rgb(theme.muted))
                        .child(div().min_w_0().truncate().child(file_name))
                        .children(queued_badge.map(|badge| div().flex_none().child(badge))),
                )
            })
            .child(
                div()
                    .debug_selector(|| "loopback-result-title".into())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(data_preview.map(|preview| {
                div()
                    .px(px(6.))
                    .py(px(4.))
                    .rounded(px(crate::config::corners::CONTROL))
                    .bg(rgb(theme.background))
                    .text_color(rgb(theme.subtext()))
                    .truncate()
                    .child(preview)
            }))
            .child(div().text_color(rgb(theme.subtext())).child(question))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(6.))
                    .child(dismiss_button)
                    .child(copy_button)
                    .children(send_button),
            )
            .children(self.overlay_probe(super::Overlay::Notice(NoticeCard::PageResult)));

        Some(card.into_any_element())
    }

    fn take_loopback_result(
        &mut self,
        id: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<PendingResult> {
        let taken = cx
            .try_global::<Loopback>()
            .is_some()
            .then(|| cx.update_global::<Loopback, _>(|loopback, _| loopback.take(id)))
            .flatten();
        let ids = open_window_ids(cx);
        let my_id = window.window_handle().window_id().as_u64();
        self.browser.loopback_result = cx
            .try_global::<Loopback>()
            .and_then(|loopback| loopback.front_for(my_id, &ids))
            .map(|(result, count)| (result.clone(), count));
        cx.notify();
        cx.refresh_windows();
        taken
    }

    /// Whether this window's live endpoint or driving core tab matches
    /// `recipient.scope`, preventing delivery to a different host that happens
    /// to share `recipient.pane_id` when `page.daemon` was absent.
    fn matches_loopback_recipient(&self, recipient: &super::FeedbackKey) -> bool {
        if let Some(core_scope) = self.core_pane_scope(&recipient.pane_id) {
            return core_scope == recipient.scope;
        }
        !recipient.pane_id.starts_with("core@")
            && self
                .endpoints
                .get(self.selected_endpoint)
                .is_some_and(|endpoint| super::scope(endpoint) == recipient.scope)
    }

    pub(crate) fn confirm_loopback_result(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.take_loopback_result(id, window, cx) else {
            return;
        };
        let text = format_prompt(&result);
        let Some(recipient) = result.page.recipient.clone() else {
            crate::window::clipboard::write::write_item(ClipboardItem::new_string(text), cx);
            self.show_flash(Flash::success(fl!("browser-loopback-result-copied")), cx);
            return;
        };
        let target = Target {
            daemon: result.page.daemon.as_deref(),
            workspace: None,
            pane: Some(&recipient.pane_id),
            terminal: None,
        };
        let mut delivered = self
            .matches_loopback_recipient(&recipient)
            .then(|| self.deliver_requested_notes(&target, &text, cx))
            .flatten();
        if delivered.is_none() {
            let my_id = window.window_handle().window_id();
            for handle in crate::control::main_windows(cx) {
                if handle.window_id() == my_id {
                    continue;
                }
                if let Ok(Some(to)) = handle.update(cx, |view, _, cx| {
                    view.matches_loopback_recipient(&recipient)
                        .then(|| view.deliver_requested_notes(&target, &text, cx))
                        .flatten()
                }) {
                    delivered = Some(to);
                    break;
                }
            }
        }
        let to = delivered.unwrap_or_else(|| {
            let feedback = cx.default_global::<Feedback>();
            let to = if feedback.is_waiting(&recipient) {
                NotesTo::Agent
            } else {
                NotesTo::Kept
            };
            feedback.keep(
                Batch {
                    target: recipient,
                    text,
                },
                None,
            );
            to
        });
        let flash = match to {
            NotesTo::Agent => fl!("browser-loopback-result-sent"),
            NotesTo::Kept => fl!("browser-loopback-result-kept"),
        };
        self.show_flash(Flash::success(flash), cx);
    }

    pub(crate) fn copy_loopback_result(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.take_loopback_result(id, window, cx) else {
            return;
        };
        crate::window::clipboard::write::write_item(
            ClipboardItem::new_string(format_prompt(&result)),
            cx,
        );
        self.show_flash(Flash::success(fl!("browser-loopback-result-copied")), cx);
    }

    pub(crate) fn dismiss_loopback_result(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.take_loopback_result(id, window, cx);
    }
}
