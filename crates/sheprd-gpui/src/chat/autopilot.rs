//! Auto in the desktop chat: each chat's
//! [`sheprd_remote_control::control::autopilot::Autopilot`] looks at the
//! chat and its Next suggestions twice a second, sends the next one as a
//! prompt once a turn ends, and announces a pull request ready to merge.
//! The band over the composer shows what it does (`view::autopilot`).

use super::next_steps::{Chip, hint_chip};
use crate::{SheprdWindow, i18n::fl};
use gpui::Context;
use sheprd_chat_protocol::{Command, Status};
use sheprd_chat_protocol::{EntryKind, Transcript};
use sheprd_remote_control::control::autopilot::{Action, Input, Prompt};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// How often Auto looks at the chats.
const EVERY: Duration = Duration::from_millis(500);
/// How long the app remembers a step Auto sent: past any turn and the
/// settling that follows, so no window sends the same step again meanwhile.
const KEEP: Duration = Duration::from_secs(600);
/// Steps remembered at most, oldest dropped first.
const LIMIT: usize = 256;

/// A step Auto sent from some window of this app.
struct Sent {
    at: Instant,
    chat: String,
    key: String,
    text: String,
}

/// Every window's steps, so two windows showing one chat send each step
/// once, and neither takes the other's prompt for the person's.
static SENT: Mutex<Vec<Sent>> = Mutex::new(Vec::new());

/// Claims `key` for `chat`, sending `text`, unless a window sent it lately.
fn claim(chat: &str, key: &str, text: &str, now: Instant) -> bool {
    let Ok(mut sent) = SENT.lock() else {
        return false;
    };
    sent.retain(|step| now.duration_since(step.at) < KEEP);
    if sent.iter().any(|step| step.chat == chat && step.key == key) {
        return false;
    }
    if sent.len() == LIMIT {
        sent.remove(0);
    }
    sent.push(Sent {
        at: now,
        chat: chat.to_owned(),
        key: key.to_owned(),
        text: text.to_owned(),
    });
    true
}

/// Whether any window's Auto sent `text` to `chat` lately. Failing to tell
/// counts as Auto's, which leaves the limit in place.
fn sent_by_auto(chat: &str, text: &str, now: Instant) -> bool {
    let Ok(sent) = SENT.lock() else {
        return true;
    };
    sent.iter()
        .any(|step| now.duration_since(step.at) < KEEP && step.chat == chat && step.text == text)
}

/// The person acted in `chat`: its steps may be sent again.
pub(crate) fn forget(chat: &str) {
    if let Ok(mut sent) = SENT.lock() {
        sent.retain(|step| step.chat != chat);
    }
}

/// The newest prompt in `transcript`, from any device, with whether the
/// person rather than a guest wrote it, and whether the turn
/// since ended because someone stopped it.
fn latest(transcript: &Transcript) -> (Option<(u64, String, bool)>, bool) {
    // Only the newest turn's end counts.
    let mut newest: Option<bool> = None;
    for entry in transcript.entries.iter().rev() {
        match &entry.kind {
            EntryKind::Turn(summary) if newest.is_none() => {
                newest = Some(summary.end == sheprd_chat_protocol::TurnEnd::Cancelled);
            }
            EntryKind::User { text, guest, .. } => {
                let prompt = (entry.id.0, text.clone(), guest.is_none());
                return (Some(prompt), newest.unwrap_or(false));
            }
            _ => {}
        }
    }
    (None, newest.unwrap_or(false))
}

impl SheprdWindow {
    /// Runs every tick, acting at most every [`EVERY`].
    pub(super) fn poll_chat_autopilot(&mut self, now: Instant, cx: &mut Context<Self>) {
        if self
            .chats
            .autopilot_at
            .is_some_and(|at| now.duration_since(at) < EVERY)
        {
            return;
        }
        self.chats.autopilot_at = Some(now);
        let ids: Vec<String> = self
            .chats
            .all_panes()
            .map(|pane| pane.target.pane_id.clone())
            .collect();
        let shortcuts = crate::text_shortcuts::Store::current(cx);
        let mut changed = false;
        for id in ids {
            let Some(chat) = self.chats.pane(&id) else {
                continue;
            };
            let live = self.chat_recommendations(chat, cx);
            let transcript = chat.session.transcript();
            let busy = transcript.status != Status::Idle
                || transcript.turn.is_some()
                || !transcript.queued.is_empty();
            let asking = !transcript.permissions.is_empty() || transcript.read_only;
            let composing = !chat.attachments.is_empty()
                || chat.uploading > 0
                || chat
                    .composer
                    .as_ref()
                    .is_some_and(|input| !input.read(cx).text().trim().is_empty());
            let (prompt, cancelled) = latest(transcript);
            let target = chat.chat_target.clone();
            let Some(pane) = self.chats.pane_mut(&id) else {
                continue;
            };
            let before = pane.autopilot.phase();
            let action = pane.autopilot.tick(Input {
                suggestions: &live,
                busy,
                asking,
                composing,
                cancelled,
                prompt: prompt.map(|(id, text, person)| Prompt {
                    id,
                    person: person && !sent_by_auto(&target, &text, now),
                }),
                now,
            });
            changed |= before != pane.autopilot.phase();
            match action {
                Some(Action::Send { key, .. }) => {
                    let Some(chip) = live
                        .hints
                        .iter()
                        .find(|hint| hint.key == key)
                        .map(|hint| hint_chip(hint, &shortcuts))
                    else {
                        continue;
                    };
                    if claim(&target, &key, &chip.text, now) {
                        self.send_chat_auto_step(&id, &chip, cx);
                    }
                }
                Some(Action::Ready { pull_request }) => {
                    self.announce_chat_ready(&id, pull_request, now, cx);
                }
                Some(Action::Refresh) => self.refresh_chat_pr(&id),
                None => {}
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Sends `chip` as Auto's next prompt in `pane_id`.
    fn send_chat_auto_step(&mut self, pane_id: &str, chip: &Chip, cx: &mut Context<Self>) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.history.push(&chip.text, pane.session.transcript());
        let mut origin = pane.target.origin(cx);
        if let Some(id) = &chip.shortcut {
            origin.shortcuts = crate::text_shortcuts::Store::hints_after_use(cx, id);
        }
        let sent = pane.send(Command::Prompt {
            attachments: Vec::new(),
            origin: Some(origin),
            text: chip.text.clone(),
        });
        match sent {
            Ok(_) => {
                tracing::info!(pane = pane_id, step = %chip.label, "Auto sent the next step");
                pane.next.hidden_hints.clear();
            }
            Err(error) => {
                pane.error = Some(crate::i18n::Localize::localize(&error));
            }
        }
        cx.notify();
    }

    /// Tells the person `pane_id`'s pull request is ready to merge.
    fn announce_chat_ready(
        &mut self,
        pane_id: &str,
        pull_request: Option<u64>,
        now: Instant,
        cx: &mut Context<Self>,
    ) {
        use sheprd_client::protocol::{SemanticNotification, SemanticNotificationKind};
        let Some(chat) = self.chats.pane(pane_id) else {
            return;
        };
        let (endpoint, workspace) = self
            .chat_workspace_id(chat)
            .map_or((self.selected_endpoint, None), |(index, id)| {
                (index, Some(id))
            });
        let title = match pull_request {
            Some(number) => fl!("chat-auto-ready-title", number = number),
            None => fl!("chat-auto-ready-title-plain"),
        };
        let notice = crate::notifications::Notice::new(
            SemanticNotification {
                kind: SemanticNotificationKind::Finished,
                title,
                body: Some(fl!("chat-auto-ready-body")),
                sound: None,
                agent: None,
                workspace_id: workspace,
                tab_id: None,
                pane_id: Some(pane_id.to_owned()),
                position: Some(self.config.notifications.position),
            },
            now,
        )
        .with_snapshot(self.live.snapshot.as_deref());
        let Some(endpoint) = self.endpoints.get_mut(endpoint) else {
            return;
        };
        endpoint.toasts.receive([notice]);
        self.tick_toasts(self.menu.page.is_some() || self.toasts_hidden, now, cx);
    }

    /// The person turned Auto on or off in `pane_id`.
    pub(crate) fn set_chat_autopilot(&mut self, pane_id: &str, on: bool, cx: &mut Context<Self>) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.autopilot.set(on);
        forget(&pane.chat_target);
        // Act on it at the next tick rather than after the pause.
        self.chats.autopilot_at = None;
        cx.notify();
    }

    /// A script turned Auto on or off in `pane_id`. Unlike the person's
    /// switch, it keeps the step count and any stop.
    pub(crate) fn choose_chat_autopilot(
        &mut self,
        pane_id: &str,
        on: bool,
        was: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.chats.pane_mut(pane_id) else {
            return;
        };
        pane.autopilot.choose(on, was);
        self.chats.autopilot_at = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
