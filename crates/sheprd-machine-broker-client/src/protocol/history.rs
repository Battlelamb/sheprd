//! Who used which machine, as the broker remembers it on disk.

use super::{AuditEntry, Owner};
use serde::{Deserialize, Serialize};

/// Most turns, and most events, returned in one history reply.
pub const MAX_HISTORY_LIMIT: u32 = 1000;

/// One stretch of one client driving one machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub id: i64,
    pub machine: String,
    pub owner: Owner,
    /// Unix milliseconds.
    pub started_ms: u64,
    /// `None` while it is still going.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<TurnEnd>,
    /// Programs run in the guest.
    pub commands: u32,
    pub screenshots: u32,
    /// Clicks, drags, scrolls, keys, and typing. Pointer moves are not counted.
    pub inputs: u32,
}

/// How a [`Turn`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    // keep-sorted start
    /// A person ended every agent's turn at once.
    Disconnected,
    /// The client went quiet for the length of its lease.
    Expired,
    /// The person returned the machine to a waiting agent.
    HandedBack,
    HandedOff,
    /// The broker stopped while it was going.
    Interrupted,
    /// A person took over and the agent waits; it may start another turn.
    Parked,
    Released,
    TakenOver,
    // keep-sorted end
    /// Sent by a newer broker.
    #[serde(other)]
    Unknown,
}

/// The turns and notable events of a stretch of time, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    /// Turns that were going at any moment in it.
    pub turns: Vec<Turn>,
    pub events: Vec<AuditEntry>,
    /// Whether older turns or events in it were left out for the limit.
    #[serde(default)]
    pub truncated: bool,
    /// Why nothing is being kept, when history is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}
