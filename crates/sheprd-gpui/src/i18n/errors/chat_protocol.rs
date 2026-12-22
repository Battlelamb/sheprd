//! The chat attach protocol's failures, from `error-chat-protocol.ftl`:
//! frames a chat or a phone's remote control connection cannot use. IDs are
//! placeables, written as the protocol's `Display` writes them.

use super::Localize;
use crate::i18n::fl;
use sheprd_chat_protocol::{
    Error, MAX_ACTIVITIES, MAX_ACTIVITY_TEXT, MAX_BRIEFS, MAX_PULL_REQUESTS,
};

impl Localize for Error {
    fn localize(&self) -> String {
        match self {
            // keep-sorted start
            Self::ActivityLimit => {
                fl!("error-chat-protocol-activity-limit", count = MAX_ACTIVITIES)
            }
            Self::ActivityText => {
                fl!(
                    "error-chat-protocol-activity-text",
                    bytes = MAX_ACTIVITY_TEXT
                )
            }
            Self::Brief(sheprd_chat_protocol::brief::Error::Limit) => {
                fl!("error-chat-protocol-brief-limit", count = MAX_BRIEFS)
            }
            Self::Brief(sheprd_chat_protocol::brief::Error::NotPrompt(id)) => {
                fl!(
                    "error-chat-protocol-brief-not-prompt",
                    id = format!("{id:?}")
                )
            }
            Self::DuplicatePermission(id) => {
                fl!(
                    "error-chat-protocol-duplicate-permission",
                    id = format!("{id:?}")
                )
            }
            Self::EmptyFrame => fl!("error-chat-protocol-empty-frame"),
            Self::EntryOrder { id, last } => fl!(
                "error-chat-protocol-entry-order",
                id = format!("{id:?}"),
                last = format!("{last:?}")
            ),
            Self::FrameLimit { len } => fl!("error-chat-protocol-frame-limit", bytes = *len),
            Self::InvalidEndpoint => fl!("error-chat-protocol-invalid-endpoint"),
            Self::Io(_) => fl!("error-chat-protocol-io"),
            Self::Json(_) => fl!("error-chat-protocol-json"),
            Self::NoModes => fl!("error-chat-protocol-no-modes"),
            Self::NotText(id) => fl!("error-chat-protocol-not-text", id = format!("{id:?}")),
            Self::PullRequest => fl!("error-chat-protocol-pull-request"),
            Self::PullRequestLimit => fl!(
                "error-chat-protocol-pull-request-limit",
                count = MAX_PULL_REQUESTS
            ),
            Self::QuestionAnswersLimit(id) => fl!(
                "error-chat-protocol-question-answers-limit",
                id = format!("{id:?}")
            ),
            Self::Rail(_) => fl!("error-chat-protocol-rail"),
            Self::RailPanelLimit => fl!(
                "error-chat-protocol-rail-panel-limit",
                count = sheprd_chat_protocol::MAX_RAIL_PANELS
            ),
            Self::RailTab => fl!(
                "error-chat-protocol-rail-tab",
                count = sheprd_chat_protocol::rail_tab::MAX_OPEN
            ),
            // Records are read and written only off the UI thread and never
            // shown; one message covers their failures.
            Self::Restore(_) => fl!("error-chat-protocol-restore"),
            Self::SettingsLimit { len } => fl!("error-chat-protocol-settings-limit", bytes = *len),
            // A thread a chat program sent out of bounds; its details stay
            // in the log.
            Self::Thread(_) => fl!("error-chat-protocol-thread"),
            Self::UnknownEntry(id) => {
                fl!("error-chat-protocol-unknown-entry", id = format!("{id:?}"))
            }
            Self::UnknownPermission(id) => fl!(
                "error-chat-protocol-unknown-permission",
                id = format!("{id:?}")
            ),
            // keep-sorted end
        }
    }
}
