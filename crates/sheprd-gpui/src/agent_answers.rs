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
//! answers, to say what is asked. So does one that cannot be shown whole:
//! nobody should allow a command whose end they were not shown. A title may
//! say less than the call does (a command's first line, an edit's file), so
//! what is allowed is read from the call itself ([`detail`]).
// i18n: migrated

use crate::{
    SheprdWindow,
    chat::{self, Target, chats::ChatPane},
    notifications::safe_text,
};
use gpui::{App, Context, Global};
use sheprd_chat_protocol::{
    Command, EntryKind, Permission, PermissionId, PermissionKind, ToolContent, ToolKind, Transcript,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Characters and lines shown of what an agent asks.
const TEXT_LIMIT: usize = 400;
const TEXT_LINES: usize = 6;
/// Characters shown of one answer, which agents name themselves.
const LABEL_LIMIT: usize = 80;

/// How long a sent answer may go without its chat moving on before its
/// choices come back.
const UNTAKEN: Duration = Duration::from_secs(5);

/// An answer on its way to its chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Sent {
    chat: String,
    epoch: Uuid,
    permission: PermissionId,
    pub label: String,
    at: Instant,
}

/// The answers on their way, whichever window or panel they were given in,
/// so no other one offers the same request again meanwhile.
#[derive(Debug, Default)]
pub(crate) struct Outbox(Vec<Sent>);

impl Global for Outbox {}

impl Outbox {
    pub(crate) fn sent<'a>(request: &Request, cx: &'a App) -> Option<&'a Sent> {
        let now = Instant::now();
        cx.try_global::<Self>()?.0.iter().find(|sent| {
            now.saturating_duration_since(sent.at) < UNTAKEN
                && sent.chat == request.chat
                && sent.epoch == request.epoch
                && sent.permission == request.permission
        })
    }

    fn note(request: &Request, label: String, cx: &mut App) {
        let now = Instant::now();
        let sent = &mut cx.default_global::<Self>().0;
        sent.retain(|sent| now.saturating_duration_since(sent.at) < UNTAKEN);
        sent.push(Sent {
            chat: request.chat.clone(),
            epoch: request.epoch,
            permission: request.permission,
            label,
            at: now,
        });
    }
}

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
    /// What is asked, in its own lines.
    pub text: String,
    /// What the call it is about would run, when the text does not say it.
    pub detail: Option<String>,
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
        let (text, mut whole) = shown(text);
        let detail = if permission.question.is_some() {
            None
        } else if let Some(detail) = detail(permission, transcript) {
            (!detail.is_empty()).then(|| {
                let (detail, all) = shown(&detail);
                whole &= all;
                detail
            })
        } else {
            whole = false;
            None
        };
        let answers = Some(answers(permission))
            .filter(|answers| whole && answers.iter().all(|(_, whole)| *whole))
            .unwrap_or_default();
        Some(Self {
            chat: pane.target.pane_id.clone(),
            target: pane.target.clone(),
            epoch: pane.session.since()?.epoch,
            permission: permission.id,
            text,
            detail: detail.filter(|_| whole),
            answers: answers.into_iter().map(|(answer, _)| answer).collect(),
        })
    }
}

/// What allowing `permission` runs, beyond its title: empty when the title
/// says it all, and None when neither does. The chat then shows more than a
/// line can: an edit's diff, or a call it only names.
fn detail(permission: &Permission, transcript: &Transcript) -> Option<String> {
    let title = permission.title.trim();
    // `command_title` in sheprd-acp: "`first line` (+2 more lines)".
    let cut = [
        "more line)",  // i18n: data
        "more lines)", // i18n: data
    ]
    .iter()
    .any(|end| title.ends_with(end));
    let Some(call) = &permission.call_id else {
        return (!cut).then(String::new);
    };
    let tool = transcript
        .entries
        .iter()
        .rev()
        .find_map(|entry| match &entry.kind {
            EntryKind::Tool(tool) if tool.call_id == *call => Some(tool),
            _ => None,
        })?;
    let mut texts = Vec::new();
    for content in &tool.content {
        match content {
            ToolContent::Text { text } => texts.push(text.trim()),
            _ => return None,
        }
    }
    texts.retain(|text| !text.is_empty() && *text != title.trim_matches('`'));
    let said = match tool.kind {
        ToolKind::Edit => false,
        // Only a title that quotes its command says what runs.
        ToolKind::Execute => title
            .strip_prefix('`')
            .and_then(|quoted| quoted.rsplit_once('`'))
            .is_some_and(|(command, rest)| {
                if cut {
                    texts
                        .iter()
                        .any(|text| text.lines().next() == Some(command))
                } else {
                    rest.is_empty()
                }
            }),
        ToolKind::Fetch | ToolKind::Read | ToolKind::Search => !cut,
        // Named by the agent or by a tool whose input is not known here.
        _ => !texts.is_empty(),
    };
    // Such as the folder a search reads. Only a title that is exactly the
    // file it reads says it already: a search for `src` in `/` does not.
    texts.extend(
        tool.locations
            .iter()
            .map(String::as_str)
            .filter(|path| title.strip_prefix("Read ") != Some(*path)), // i18n: data
    );
    said.then(|| texts.join("\n"))
}

/// Every answer the agent offers, in its order, and whether its label shows
/// its whole name.
fn answers(permission: &Permission) -> Vec<(Answer, bool)> {
    if let Some(question) = &permission.question {
        if question.multiple {
            return Vec::new();
        }
        return question
            .options
            .iter()
            .map(|option| {
                let (label, whole) = one_line(&option.label, LABEL_LIMIT);
                let answer = Answer {
                    label,
                    command: Command::AnswerQuestion {
                        answers: vec![option.label.clone()],
                        permission: permission.id,
                    },
                    allows: None,
                };
                (answer, whole)
            })
            .collect();
    }
    permission
        .options
        .iter()
        .map(|option| {
            let (label, whole) = one_line(&option.name, LABEL_LIMIT);
            let answer = Answer {
                label,
                command: Command::Answer {
                    option: option.id.clone(),
                    permission: permission.id,
                },
                allows: match option.kind {
                    kind if kind.allows() => Some(true),
                    PermissionKind::RejectOnce | PermissionKind::RejectAlways => Some(false),
                    _ => None,
                },
            };
            (answer, whole)
        })
        .collect()
}

/// What an agent asks as it is shown, and whether that is all of it: not cut
/// short, and with no character left out for being unsafe to show.
fn shown(text: &str) -> (String, bool) {
    let text = text.trim();
    let mut left = TEXT_LIMIT;
    let mut whole = text.lines().count() <= TEXT_LINES;
    let lines: Vec<String> = text
        .lines()
        .take(TEXT_LINES)
        .map(|line| {
            let (line, all) = one_line(line, left);
            left = left.saturating_sub(line.chars().count());
            whole &= all;
            line
        })
        .collect();
    (lines.join("\n"), whole)
}

/// Agent text as one line of at most `limit` characters, and whether that is
/// all of it. Runs of spaces show as one.
fn one_line(text: &str, limit: usize) -> (String, bool) {
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = words(text);
    let line = words(&safe_text(&text, limit));
    let whole = line == text;
    (line, whole)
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
        self.chats.at(target).is_some_and(|pane| {
            pane.target.pane_id == chat
                && pane.session.since().map(|cursor| cursor.epoch) == Some(epoch)
                && pane
                    .session
                    .transcript()
                    .permissions
                    .iter()
                    .any(|waiting| waiting.id == permission)
        })
    }

    /// Sends answer `index` of `request`, and notes it in the [`Outbox`].
    /// False when the chat no longer waits on that very request, and nothing
    /// is sent.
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
        Outbox::note(request, answer.label.clone(), cx);
        Ok(true)
    }
}
