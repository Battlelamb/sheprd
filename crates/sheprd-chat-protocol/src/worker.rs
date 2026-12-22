//! What a delegated chat tells the chat that started it, so an orchestrating
//! agent hears from its workers instead of polling them.

use serde::{Deserialize, Serialize};

use crate::Agent;

/// The most of a worker's words a report carries, in characters.
pub const MAX_WORKER_TEXT: usize = 3_000;

/// Why a worker reports.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerState {
    /// Its turn ended and nothing it started still runs.
    Finished,
    /// It waits for an answer only the person can give.
    Asking,
    /// Its turn or its agent failed.
    Failed,
    /// The person stopped it.
    Stopped,
}

/// One report, sent over the parent's local attach socket.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkerReport {
    pub state: WorkerState,
    /// The first line of the brief the worker was started with.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    /// The pane it runs in, for the parent's `--pane`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    /// Background commands it left running.
    #[serde(default)]
    pub running: usize,
    /// Its last reply, its question, or the error.
    pub text: String,
}
