//! The "View" window's logic: streaming a VM's screen and, while the menu bar
//! holds that VM's human lease, sending it the person's mouse and keyboard.
//!
//! Everything goes through the broker: frames through a read-only watcher
//! lease, input through the human lease, so an agent driving the VM is never
//! interrupted by a viewer and a viewer can never post input on its own.

pub mod control;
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

/// How long the title explains that input needs the human lease.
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

/// The viewer window's title: the machine, then what the person can do.
/// `stalled` says a Take Over or Release request did not happen in time.
pub fn window_title(
    machine: &str,
    state: &ViewerState,
    controlling: bool,
    stalled: bool,
    now: Instant,
) -> String {
    let detail = match &state.status {
        ViewerStatus::Connecting => "Connecting…".to_owned(),
        ViewerStatus::Failed(reason) => reason.clone(),
        ViewerStatus::Live => {
            let hinted = state
                .view_only_hint_at
                .is_some_and(|at| now.saturating_duration_since(at) < VIEW_ONLY_HINT);
            if controlling {
                match &state.input_error {
                    Some(error) => format!("Controlling · {error}"),
                    None => "Controlling".to_owned(),
                }
            } else if hinted {
                "View only · click Take Over to use mouse and keyboard".to_owned()
            } else {
                "View only".to_owned()
            }
        }
    };
    if stalled {
        // The worker's reason is in the menu bar menu's Error line.
        format!("{machine} — {detail} · control did not change, see the menu bar")
    } else {
        format!("{machine} — {detail}")
    }
}

#[cfg(test)]
mod tests;
