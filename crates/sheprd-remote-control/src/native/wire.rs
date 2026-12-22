//! The messages of the live socket (`/api/v2/live`), one JSON object per
//! text frame, as `docs/ios-app-plan.md` specifies them.

use super::model::{ChatSnapshot, Home, Run};
use crate::control::phone::{Drive, Outcome};
use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::{Change, Cursor};

/// A view the phone follows. The same view subscribed again replaces the
/// first subscription.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "view")]
pub(crate) enum View {
    Home,
    Chat { pane: String },
    Term { pane: String },
}

/// What the phone sends.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub(crate) enum ClientMessage {
    Subscribe {
        #[serde(flatten)]
        view: View,
        /// The cursor of the chat transcript the phone holds already.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<Cursor>,
        /// The terminal the phone draws, for `term`: while it follows the
        /// view, Herdr sizes the pane's terminal to it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<TermSize>,
        /// For `chat`: followed while no screen shows it, so it opens
        /// current. It neither marks the chat's answers seen nor keeps a
        /// view a screen shows from starting.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        background: bool,
        /// For `chat`: the phone reads the chat's draft changes. Without
        /// it each is sent as the attached-client count, which apps that
        /// predate drafts decode.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        drafts: bool,
        /// For `chat`: the phone reads interactive ACP agent sign-in prompts
        /// (`Change::Auth`, `Transcript::auth`). Without it each is sent as
        /// the attached-client count so older phones stay compatible.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auth: bool,
        /// For `home`: after the first `home`, the phone reads
        /// `home_changes`, which carry only the workspaces that changed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        changes: bool,
    },
    Unsubscribe {
        #[serde(flatten)]
        view: View,
    },
    /// Swiped a followed terminal: positive `lines` scroll up toward its
    /// history, negative down. Only a terminal followed at the phone's
    /// size scrolls.
    TermScroll { pane: String, lines: i32 },
    /// Follows a terminal as its raw output (`term_bytes`) in place of
    /// `term_screen`, held at `columns` by `rows` while it does. Sent
    /// again, it resizes and paints afresh.
    TermAttach {
        pane: String,
        columns: u16,
        rows: u16,
    },
    /// Stops a terminal followed with `term_attach`, which hands its size
    /// back to the layout.
    TermDetach { pane: String },
    /// The phone applied a followed terminal's bytes through `seq`, which
    /// gives the computer that much credit back.
    TermAck { pane: String, seq: u64 },
    /// Whether agents on this computer may drive the phone's app
    /// (`control::phone`), as its person set it there; sent after each
    /// connect while on, and when it changes.
    AgentControl { allowed: bool },
    /// What the phone did with drive `id`.
    Driven {
        id: u64,
        #[serde(flatten)]
        outcome: Outcome,
    },
}

/// The most lines one `term_scroll` moves; more is moved this far.
pub(crate) const MAX_SCROLL_LINES: i32 = 50;

/// A terminal size in cells, as the phone fits it to its screen.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub(crate) struct TermSize {
    pub(crate) cols: u16,
    pub(crate) rows: u16,
}

impl TermSize {
    /// The columns a phone may ask for; narrower is unreadable as a
    /// terminal, wider is no phone.
    pub(crate) const COLS: std::ops::RangeInclusive<u16> = 20..=400;
    pub(crate) const ROWS: std::ops::RangeInclusive<u16> = 5..=200;

    /// Whether Herdr may be asked to size a terminal to it.
    pub(crate) fn is_valid(self) -> bool {
        Self::COLS.contains(&self.cols) && Self::ROWS.contains(&self.rows)
    }
}

/// One change and the cursor it leads to.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Step {
    pub(crate) cursor: Cursor,
    pub(crate) change: Change,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ByeReason {
    /// The session ran out; the phone signs in again.
    Expired,
    /// The device was revoked or forgotten; the phone must pair again.
    Revoked,
}

/// What the daemon sends.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub(crate) enum ServerMessage {
    Home {
        home: Home,
    },
    /// What changed of the last `home` or `home_changes`, for a phone that
    /// subscribed with `changes`: `home` holds every field but only the
    /// workspaces that changed, and `order` every workspace's id, in
    /// order, so one missing from `home` is the phone's own copy.
    HomeChanges {
        home: Home,
        order: Vec<String>,
    },
    ChatSnapshot(Box<ChatSnapshot>),
    /// The phone's cached transcript is current; nothing to send.
    ChatResumed {
        pane: String,
        cursor: Cursor,
        connected: bool,
    },
    ChatChanges {
        pane: String,
        changes: Vec<Step>,
    },
    ChatConnection {
        pane: String,
        connected: bool,
    },
    TermScreen {
        pane: String,
        columns: usize,
        rows: Vec<Vec<Run>>,
    },
    /// A terminal's raw output, or its screens painted as escape codes when
    /// it is not a Herdr 2 one, for a phone that sent `term_attach`. With
    /// `reset`, the phone resets its emulator first, then applies `data`:
    /// the first paint, and a fresh one after the phone fell behind or the
    /// size changed, which also carries the size the bytes are for. `seq`
    /// counts every byte sent on this attach up to the end of `data`, which
    /// `term_ack` returns. `data` is base64 in JSON.
    TermBytes {
        pane: String,
        seq: u64,
        reset: bool,
        #[serde(with = "base64_bytes")]
        data: Vec<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        columns: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u16>,
    },
    /// This terminal's screen cannot be read, so it has no bytes to send:
    /// the phone follows it with `subscribe` and `term_screen` instead.
    TermUnsupported {
        pane: String,
    },
    /// The view lagged or went away: fetch it again.
    Reload {
        #[serde(flatten)]
        view: View,
    },
    /// A request refused, or a followed view that cannot go on, with the
    /// view it is about when there is one, so the phone shows it there.
    Error {
        message: String,
        #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
        view: Option<View>,
    },
    Bye {
        reason: ByeReason,
    },
    /// An agent on this computer drives the phone's app; the phone answers
    /// with `driven` and the same `id`. Sent only to a socket whose phone
    /// said `agent_control`.
    Drive {
        id: u64,
        #[serde(flatten)]
        drive: Drive,
    },
}

/// Bytes as standard base64 text: JSON frames carry no raw bytes.
mod base64_bytes {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(super) fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}
