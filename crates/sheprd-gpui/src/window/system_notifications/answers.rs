//! Buttons that answer an agent's request from its notification: allow or
//! deny a permission, or pick one of a question's first choices, without
//! switching to the app. Open sits beside them for anything else.
//!
//! A button is only as good as the request it was made for. The answer is
//! sent through the chat the window holds, and only while that chat, on the
//! same host, still waits on that same request; otherwise the press opens
//! the chat instead, so a stale banner never answers a newer request.
//! Guest prompts and read-only chats get no answer buttons: those are
//! decided in the chat itself.

use crate::{SheprdWindow, chat::Target as ChatTarget};
use gpui::{Context, SharedString, SystemNotificationAction};
use sheprd_chat_protocol::{Command, Permission, PermissionId, PermissionKind, Transcript};
use sheprd_notify::text::Ask;

/// The action id of the button that opens the chat.
pub(super) const OPEN: &str = "open"; // i18n: data
/// What starts the action id of an answer button; its index follows.
const ANSWER: &str = "answer:"; // i18n: data
/// The longest button label: agents name their options themselves.
const LABEL_LIMIT: usize = 24;
/// Banners show three buttons at most on every platform: two answers and
/// Open.
const MAX_ANSWERS: usize = 2;

/// One answer a button sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Answer {
    pub label: String,
    pub command: Command,
}

/// The request a notification offers to answer, and the chat it waits in.
#[derive(Clone, Debug)]
pub(super) struct Request {
    pub chat: String,
    pub target: ChatTarget,
    pub permission: PermissionId,
    pub answers: Vec<Answer>,
}

/// What a waiting chat asks of the user, for the notification's text and
/// buttons.
pub(super) struct Pending {
    question: bool,
    text: String,
    pub request: Option<Request>,
}

impl Pending {
    /// The oldest request `transcript` waits on, with the buttons that
    /// answer it when the chat may be answered from outside.
    pub(super) fn of(chat: &str, target: &ChatTarget, transcript: &Transcript) -> Option<Self> {
        let permission = transcript.permissions.first()?;
        let question = permission
            .question
            .as_ref()
            .map(|question| question.text.trim())
            .filter(|text| !text.is_empty());
        let answers = if transcript.read_only || permission.guest.is_some() {
            Vec::new()
        } else {
            answers(permission)
        };
        Some(Self {
            question: question.is_some(),
            text: question.unwrap_or(&permission.title).to_owned(),
            request: (!answers.is_empty()).then(|| Request {
                chat: chat.to_owned(),
                target: target.clone(),
                permission: permission.id,
                answers,
            }),
        })
    }

    pub(super) fn ask(&self) -> Ask<'_> {
        if self.question {
            Ask::Question(&self.text)
        } else {
            Ask::Approval(&self.text)
        }
    }
}

/// The answers a banner offers: a question's first choices when it takes
/// one, else allowing the request once (or always) and denying it.
pub(super) fn answers(permission: &Permission) -> Vec<Answer> {
    if let Some(question) = &permission.question {
        if question.multiple {
            return Vec::new();
        }
        return question
            .options
            .iter()
            .take(MAX_ANSWERS)
            .map(|option| Answer {
                label: label(&option.label),
                command: Command::AnswerQuestion {
                    answers: vec![option.label.clone()],
                    permission: permission.id,
                },
            })
            .collect();
    }
    let deny = [PermissionKind::RejectOnce, PermissionKind::RejectAlways]
        .into_iter()
        .find_map(|kind| permission.options.iter().find(|option| option.kind == kind));
    permission
        .allow_option()
        .into_iter()
        .chain(deny)
        .map(|option| Answer {
            label: label(&option.name),
            command: Command::Answer {
                option: option.id.clone(),
                permission: permission.id,
            },
        })
        .collect()
}

/// The buttons of a notification offering `request`, then Open.
pub(super) fn actions(request: &Request) -> Vec<SystemNotificationAction> {
    request
        .answers
        .iter()
        .enumerate()
        .map(|(index, answer)| SystemNotificationAction {
            id: format!("{ANSWER}{index}").into(),
            label: answer.label.clone().into(),
        })
        .chain(std::iter::once(SystemNotificationAction {
            id: SharedString::from(OPEN),
            label: crate::i18n::message("core-notifications-open", &[]).into(),
        }))
        .collect()
}

/// The answer an action id names, by its index in [`Request::answers`].
pub(super) fn index(action: &str) -> Option<usize> {
    action.strip_prefix(ANSWER)?.parse().ok()
}

/// An option's name as a button shows it: one line, cut short.
fn label(name: &str) -> String {
    let name = crate::notifications::safe_text(name, LABEL_LIMIT);
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl SheprdWindow {
    /// Sends answer `index` of `request` when its chat still waits on that
    /// very request. False when it does not, or the send fails: the caller
    /// opens the chat instead.
    pub(super) fn answer_from_notification(
        &mut self,
        request: &Request,
        index: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(answer) = request.answers.get(index) else {
            return false;
        };
        let waiting = self.chats.pane(&request.chat).is_some_and(|pane| {
            pane.target == request.target
                && pane
                    .session
                    .transcript()
                    .permissions
                    .iter()
                    .any(|permission| permission.id == request.permission)
        });
        if !waiting {
            return false;
        }
        match self.chat_send_checked(&request.chat, &request.target, answer.command.clone(), cx) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(error = ?error, "Could not answer from a notification");
                false
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
