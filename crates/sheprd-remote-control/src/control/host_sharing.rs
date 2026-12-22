//! The foreground Mac helper polls over the private control socket. The
//! phone sees an opaque approval ID, never an MCP credential or session ID.
use super::DeviceId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: Uuid,
    pub label: String,
    pub control: bool,
    pub active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Poll {
    pub device: DeviceId,
    pub epoch: Uuid,
    pub session: Option<Session>,
    #[serde(default)]
    pub ended: bool,
    pub answer: Option<Answer>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub ticket: Uuid,
    pub ok: bool,
    pub frame: Option<Frame>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub hash: String,
    pub jpeg: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    pub ticket: Uuid,
    pub action: Action,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Allow { id: Uuid },
    Deny { id: Uuid },
    Stop { epoch: Uuid },
    Frame { id: Uuid, since: Option<String> },
}
