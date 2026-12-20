//! The vault phone API, version 1 (`docs/mobile-secret-vault-plan.md`,
//! Delivery > Wire): how a paired phone answers an agent's secret request.
//! iOS and Android check their own copies against the same example bodies
//! (`Fixtures/vault/wire-v1.json`). Only [`DeliverItem`] holds a value,
//! which its `Debug` output redacts; no answer ever carries one.

use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::EndpointId;

pub mod lease;
pub mod sync;

/// The most items one delivery or removal takes.
pub const MAX_ITEMS: usize = 16;
/// The largest delivery or removal body.
pub const MAX_BODY: usize = 1024 * 1024;

/// Where a secret was asked for.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A `:::secret` block in a chat.
    Chat,
    /// A command run on the computer.
    Command,
}

/// One pending secret request, as the daemon parsed it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub pane: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    pub computer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub key: String,
    pub dest: String,
    pub title: String,
    /// The agent's own words: untrusted text.
    pub reason: String,
    pub source: Source,
    /// When the daemon first saw it, in Unix seconds.
    pub created: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Requests {
    pub requests: Vec<Request>,
}

/// The most `sheprd modal secret` cards Sheprd offers at once.
pub const MAX_COMMANDS: usize = 16;

/// One `sheprd modal secret` card open in Sheprd, for a phone to answer too.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CommandRequest {
    /// Random, so no two runs of the app share one.
    pub id: String,
    /// The chat whose agent ran the command, on whichever host it is: a
    /// daemon lists only the chats it has itself.
    pub endpoint: EndpointId,
    pub key: String,
    pub dest: String,
    pub title: String,
    /// The agent's own words: untrusted text.
    pub reason: String,
}

/// Every card Sheprd has open, replacing the last offer. Sent again while
/// any is, as an offer lapses when Sheprd stops renewing it.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub requests: Vec<CommandRequest>,
    /// The request being answered in Sheprd now, closed to phones for
    /// good: an offer that still lists it does not open it again, so Sheprd
    /// offers a card anew under a new id. Already answered by a phone, it is
    /// in [`Answered`] instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taking: Option<String>,
}

impl Offer {
    pub fn valid(&self) -> bool {
        let id = |id: &str| !id.is_empty() && id.len() <= 64;
        self.requests.len() <= MAX_COMMANDS
            && self.taking.as_deref().is_none_or(id)
            && self.requests.iter().all(|one| {
                id(&one.id)
                    && one.key.len() <= 128
                    && one.dest.len() <= 4096
                    && one.title.len() <= 1024
                    && one.reason.len() <= 16 * 1024
            })
    }
}

/// An offered request a phone answered, with its receipt, which the daemon
/// sends to the chat itself.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Answered {
    pub id: String,
    pub summary: String,
}

/// What a secret is for: this computer, or one workspace on it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Target {
    Computer,
    Workspace { workspace: String },
}

impl Target {
    pub fn workspace(&self) -> Option<&str> {
        match self {
            Self::Computer => None,
            Self::Workspace { workspace } => Some(workspace),
        }
    }
}

/// One value to write.
#[derive(Debug, Deserialize)]
pub struct DeliverItem {
    pub name: String,
    pub value: SecretString,
    pub target: Target,
    pub dest: String,
    /// Replace only the held copy at this generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_generation: Option<u64>,
    /// The pending request it answers.
    #[serde(default)]
    pub request: Option<String>,
    /// Write even where Git would commit the file.
    #[serde(default)]
    pub allow_tracked: bool,
}

#[derive(Debug, Deserialize)]
pub struct Deliver {
    pub items: Vec<DeliverItem>,
}

/// Why an item was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    // keep-sorted start
    InvalidDestination,
    InvalidName,
    NotIgnored,
    NoWorkspace,
    OutsideRoot,
    RequestMismatch,
    Superseded,
    TooLarge,
    UnknownRequest,
    WriteFailed,
    // keep-sorted end
}

/// What became of one delivered item.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum Delivered {
    Written { generation: u64, summary: String },
    Refused { reason: Refusal },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeliverReceipt {
    pub name: String,
    #[serde(flatten)]
    pub outcome: Delivered,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeliverReceipts {
    pub receipts: Vec<DeliverReceipt>,
}

/// One earlier write to take back.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RemoveItem {
    pub name: String,
    pub target: Target,
    pub dest: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Remove {
    pub items: Vec<RemoveItem>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Removed {
    /// Nothing from that write is left to remove.
    Absent,
    Removed,
    /// A newer write took its place, which stays.
    Superseded,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RemoveReceipt {
    pub name: String,
    pub status: Removed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RemoveReceipts {
    pub receipts: Vec<RemoveReceipt>,
}

/// What this computer holds from the phone that asks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub name: String,
    pub target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub dest: String,
    pub generation: u64,
    /// When it was written, in Unix seconds.
    pub written: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct HeldList {
    pub held: Vec<Held>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
