//! What a waiting chat asks of the user, and answering it from outside the
//! chat: the Overview's rows and the buttons of a notification.
//!
//! A [`Request`] names the very request it was read from: the chat, the
//! session run (permission ids restart with the chat program), and the
//! permission. An answer goes out only while that chat still waits on it, so
//! one given to an old drawing never answers a newer request.
//!
//! Guest prompts and read-only chats are decided in the chat itself, so they
//! make no request. A question taking several choices makes one without
//! answers, to say what is asked.
// i18n: migrated

use crate::{
    SheprdWindow,
    chat::{self, Target, chats::ChatPane},
    notifications::safe_text,
};
use gpui::Context;
use sheprd_chat_protocol::{Command, Permission, PermissionId, PermissionKind};
use uuid::Uuid;

/// Characters shown of what an agent asks.
const TEXT_LIMIT: usize = 400;
/// Characters shown of one answer, which agents name themselves.
const LABEL_LIMIT: usize = 80;

/// One answer the user can pick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answer {
    pub label: String,
    pub command: Command,
    /// Whether it allows or denies; None for a question's choice.
    pub allows: Option<bool>,
}

/// The oldest request a chat waits on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub chat: String,
    pub target: Target,
    pub epoch: Uuid,
    pub permission: PermissionId,
    pub text: String,
    pub answers: Vec<Answer>,
}

impl Request {
    pub(crate) fn of(pane: &ChatPane) -> Option<Self> {
        let transcript = pane.session.transcript();
        let permission = transcript.permissions.first()?;
        if transcript.read_only || permission.guest.is_some() {
            return None;
        }
        let text = permission
            .question
            .as_ref()
            .map(|question| question.text.as_str())
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(&permission.title);
        Some(Self {
            chat: pane.target.pane_id.clone(),
            target: pane.target.clone(),
            epoch: pane.session.since()?.epoch,
            permission: permission.id,
            text: one_line(text, TEXT_LIMIT),
            answers: answers(permission),
        })
    }
}

/// Every answer the agent offers, in its order.
fn answers(permission: &Permission) -> Vec<Answer> {
    if let Some(question) = &permission.question {
        if question.multiple {
            return Vec::new();
        }
        return question
            .options
            .iter()
            .map(|option| Answer {
                label: one_line(&option.label, LABEL_LIMIT),
                command: Command::AnswerQuestion {
                    answers: vec![option.label.clone()],
                    permission: permission.id,
                },
                allows: None,
            })
            .collect();
    }
    permission
        .options
        .iter()
        .map(|option| Answer {
            label: one_line(&option.name, LABEL_LIMIT),
            command: Command::Answer {
                option: option.id.clone(),
                permission: permission.id,
            },
            allows: match option.kind {
                kind if kind.allows() => Some(true),
                PermissionKind::RejectOnce | PermissionKind::RejectAlways => Some(false),
                _ => None,
            },
        })
        .collect()
}

/// Agent text as one bounded line.
fn one_line(text: &str, limit: usize) -> String {
    safe_text(text, limit)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl SheprdWindow {
    /// Whether the chat `chat`, still at `target` and in session run `epoch`,
    /// waits on `permission`.
    pub(crate) fn chat_waits_on(
        &self,
        chat: &str,
        target: &Target,
        epoch: Uuid,
        permission: PermissionId,
    ) -> bool {
        self.chats.pane(chat).is_some_and(|pane| {
            pane.target == *target
                && pane.session.since().map(|cursor| cursor.epoch) == Some(epoch)
                && pane
                    .session
                    .transcript()
                    .permissions
                    .iter()
                    .any(|waiting| waiting.id == permission)
        })
    }

    /// Sends answer `index` of `request`. False when the chat no longer waits
    /// on that very request, and nothing is sent.
    pub(crate) fn answer_request(
        &mut self,
        request: &Request,
        index: usize,
        cx: &mut Context<Self>,
    ) -> chat::Result<bool> {
        let Some(answer) = request.answers.get(index) else {
            return Ok(false);
        };
        if !self.chat_waits_on(
            &request.chat,
            &request.target,
            request.epoch,
            request.permission,
        ) {
            return Ok(false);
        }
        self.chat_send_checked(&request.chat, &request.target, answer.command.clone(), cx)?;
        Ok(true)
    }
}
