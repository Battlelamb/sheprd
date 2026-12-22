//! A machine's live screen: streaming it and, while this app holds the
//! machine's human lease, sending it the person's mouse and keyboard.
//!
//! Everything goes through the broker: frames through a read-only watcher
//! lease, input through the human lease, so an agent driving the VM is never
//! interrupted by a viewer and a viewer can never post input on its own.

pub mod input;
pub mod picture;
pub mod session;

use sheprd_machine_broker_client::protocol::LeaseId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

pub use session::{ViewerSession, ViewerState, ViewerStatus};

/// How long a note explains that input needs the human lease.
const VIEW_ONLY_HINT: Duration = Duration::from_secs(4);

/// The human leases the menu bar's worker holds, by machine name, published
/// for viewer windows to post input with.
#[derive(Clone, Debug, Default)]
pub struct HumanLeases(Arc<Mutex<HashMap<String, LeaseId>>>);

impl HumanLeases {
    pub fn get(&self, machine: &str) -> Option<LeaseId> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(machine)
            .cloned()
    }

    /// Replaces the published leases with the worker's current ones.
    pub fn publish(&self, leases: &HashMap<String, LeaseId>) {
        let mut published = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *published != *leases {
            published.clone_from(leases);
        }
    }
}

/// What to say over a machine's screen: why there is no picture, what the
/// guest refused, or that the person has to take over to type.
pub fn status_line(state: &ViewerState, controlling: bool, now: Instant) -> Option<String> {
    match &state.status {
        ViewerStatus::Connecting => Some("Connecting…".to_owned()),
        ViewerStatus::Failed(reason) => Some(reason.clone()),
        ViewerStatus::Live if controlling => state.input_error.clone(),
        ViewerStatus::Live => state
            .view_only_hint_at
            .is_some_and(|at| now.saturating_duration_since(at) < VIEW_ONLY_HINT)
            .then(|| "Take over to use the mouse and keyboard".to_owned()),
    }
}

#[cfg(test)]
mod tests;
