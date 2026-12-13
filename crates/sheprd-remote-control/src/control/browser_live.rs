//! Per-page requests from paired devices. Never put a page script, local
//! filename, cookie, or desktop control-socket command on this wire.
use super::{DeviceId, changes::AskId, machines::MAX_FRAME_JPEG_BASE64};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub session: String,
    pub workspace: String,
    pub frame: u64,
    pub action: Action,
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Browser command (private)")
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Watch {},
    Frame {},
    Claim {},
    Release {},
    Stop {},
    Tap { x: u16, y: u16 },
    Scroll { dy: i32 },
    Insert { text: String },
    Back {},
    Forward {},
    Reload {},
    Navigate { url: String },
    NewTab { url: String },
    Dialog { accept: bool, text: Option<String> },
}

impl Command {
    pub fn valid(&self) -> bool {
        self.session.len() == 36
            && uuid::Uuid::parse_str(&self.session).is_ok()
            && !self.workspace.is_empty()
            && self.workspace.len() <= 256
            && match &self.action {
                Action::Tap { x, y } => *x < 10000 && *y < 10000,
                Action::Scroll { dy } => (1..=2000).contains(&dy.unsigned_abs()),
                Action::Insert { text } => {
                    !text.is_empty() && text.len() <= 2048 && !text.chars().any(char::is_control)
                }
                Action::Dialog { text, .. } => text
                    .as_ref()
                    .is_none_or(|t| t.len() <= 2048 && !t.chars().any(char::is_control)),
                Action::NewTab { url } | Action::Navigate { url } => {
                    url.len() <= 2048
                        && !url.chars().any(char::is_control)
                        && url::Url::parse(url).is_ok_and(|u| {
                            matches!(u.scheme(), "http" | "https")
                                && u.username().is_empty()
                                && u.password().is_none()
                        })
                }
                _ => true,
            }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub id: AskId,
    pub boot: String,
    pub tab: u64,
    pub device: DeviceId,
    pub name: String,
    pub command: Command,
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Answer {
    Waiting,
    Busy,
    Ended,
    Private,
    Stale,
    Unavailable,
    Ready {
        control: bool,
        frame: u64,
        jpeg: String,
    },
    Unchanged {
        frame: u64,
        control: bool,
    },
    Applied,
    Created,
    Dialog {
        frame: u64,
        kind: DialogKind,
        message: String,
        origin: String,
    },
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DialogKind {
    Alert,
    Confirm,
    Prompt,
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Browser answer (private)")
    }
}

impl Answer {
    pub fn valid(&self) -> bool {
        match self {
            Self::Unchanged { frame, .. } => *frame > 0,
            Self::Dialog {
                frame,
                message,
                origin,
                ..
            } => *frame > 0 && message.len() <= 4096 && origin.len() <= 1024,
            Self::Ready { frame, jpeg, .. } => {
                *frame > 0 && !jpeg.is_empty() && jpeg.len() <= MAX_FRAME_JPEG_BASE64
            }
            _ => true,
        }
    }
}
