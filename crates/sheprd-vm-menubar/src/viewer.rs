//! Small pictures of the machines that run, through a read-only watcher lease
//! at the broker, and what the large one of [`crate::guest_view`] needs to
//! know: whose lease lets the person type, and what to say over it.

pub mod gate;
pub mod picture;
pub mod session;

use sheprd_machine_broker_client::protocol::LeaseId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

pub use session::{ViewerSession, ViewerState, ViewerStatus};

/// How long a machine that runs may take to show itself.
const SLOW: Duration = Duration::from_secs(8);
/// How long a note explains that input needs the human lease.
const VIEW_ONLY_HINT: Duration = Duration::from_secs(4);

/// The human leases the menu bar's worker holds, by machine name, published
/// so that its screen knows whether to send input.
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

    /// Forgets a lease the broker no longer honours, before the worker hears.
    pub fn forget(&self, machine: &str, lease: &LeaseId) {
        let mut published = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if published.get(machine) == Some(lease) {
            published.remove(machine);
        }
    }

    /// Replaces the published leases with the worker's current ones.
    pub fn publish(&self, leases: &HashMap<String, LeaseId>) {
        let mut published = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if *published != *leases {
            published.clone_from(leases);
        }
    }
}

/// What to say over a machine's screen: that it has shown nothing for
/// `waited`, or that the person, who is not `driving`, has to take over to
/// type, as they tried to `hinted` ago.
pub fn status_line(
    driving: bool,
    waited: Option<Duration>,
    hinted: Option<Duration>,
) -> Option<&'static str> {
    if !driving && hinted.is_some_and(|ago| ago < VIEW_ONLY_HINT) {
        return Some("Take over to use the mouse and keyboard");
    }
    // A guest that turned its display off draws nothing to show.
    Some(match waited? {
        waited if waited < SLOW => "Connecting…",
        _ if driving => "No picture yet. Click here and press a key to wake its display",
        _ => "No picture yet. Its display may be asleep: take over to wake it",
    })
}

#[cfg(test)]
mod tests;
