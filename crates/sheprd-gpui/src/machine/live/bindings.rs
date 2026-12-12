//! Which virtual machines a chat pane uses, and the one its viewer shows.
//!
//! An agent may drive several machines at once, even from one command. The
//! viewer stays on the one it shows while that is in use, rather than turning
//! to whichever was touched last and reconnecting each time.

use std::time::{Duration, Instant};

/// How long an unclaimed machine stays with a chat while it keeps running.
pub(super) const BINDING_TTL: Duration = Duration::from_secs(30 * 60);
/// How long the shown machine must go unused before another in use takes over.
pub(super) const SHOWN_HOLD: Duration = Duration::from_secs(10);
/// The most machines remembered for one pane.
pub(super) const MAX_PER_PANE: usize = 4;

#[derive(Clone, Debug)]
pub(super) struct PaneBinding {
    pub(super) name: String,
    /// `(endpoint_id, label)` when borrowed from another computer.
    pub(super) remote: Option<(String, String)>,
    pub(super) claimed: bool,
    pub(super) updated_at: Instant,
}

impl PaneBinding {
    pub(super) fn is(&self, name: &str, host_id: Option<&str>) -> bool {
        self.name == name && self.remote.as_ref().map(|(id, _)| id.as_str()) == host_id
    }

    fn same(&self, other: &Self) -> bool {
        self.is(
            &other.name,
            other.remote.as_ref().map(|(id, _)| id.as_str()),
        )
    }
}

/// The machines of one pane, the shown one first. Never empty once stored.
#[derive(Debug, Default)]
pub(super) struct PaneMachines {
    machines: Vec<PaneBinding>,
    /// The person picked the shown one, so nothing but its end replaces it.
    pinned: bool,
}

impl PaneMachines {
    /// Records a use of `used`. It becomes the shown one only when the shown
    /// one no longer runs, or went unused for [`SHOWN_HOLD`] and the person
    /// did not pick it.
    pub(super) fn note(&mut self, mut used: PaneBinding, alive: impl Fn(&PaneBinding) -> bool) {
        let now = used.updated_at;
        if let Some(index) = self.machines.iter().position(|known| known.same(&used)) {
            used.claimed |= self.machines[index].claimed;
            self.machines[index] = used;
            if index > 0 && !self.holds(now, alive) {
                self.bring_first(index);
            }
            return;
        }
        if self.machines.len() >= MAX_PER_PANE
            && let Some(oldest) = (1..self.machines.len()).min_by_key(|&index| {
                (
                    self.machines[index].claimed,
                    self.machines[index].updated_at,
                )
            })
        {
            self.machines.remove(oldest);
        }
        let holds = self.holds(now, alive);
        self.machines.push(used);
        if !holds {
            self.bring_first(self.machines.len() - 1);
        }
    }

    fn holds(&self, now: Instant, alive: impl Fn(&PaneBinding) -> bool) -> bool {
        self.machines.first().is_some_and(|shown| {
            alive(shown)
                && (self.pinned || now.saturating_duration_since(shown.updated_at) < SHOWN_HOLD)
        })
    }

    fn bring_first(&mut self, index: usize) {
        self.machines[..=index].rotate_right(1);
        self.pinned = false;
    }

    /// Shows the machine the person picked, until it stops.
    pub(super) fn pick(&mut self, name: &str, host_id: Option<&str>) {
        if let Some(index) = self.machines.iter().position(|m| m.is(name, host_id)) {
            self.bring_first(index);
            self.pinned = true;
        }
    }

    /// The machine to show: the held one while it runs, else another that
    /// runs, else a claimed one that stopped.
    pub(super) fn shown(&self, alive: impl Fn(&PaneBinding) -> bool) -> Option<&PaneBinding> {
        let mut machines = self.machines.iter();
        machines
            .clone()
            .find(|machine| alive(machine))
            .or_else(|| machines.find(|machine| machine.claimed))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &PaneBinding> {
        self.machines.iter()
    }

    pub(super) fn get_mut(
        &mut self,
        name: &str,
        host_id: Option<&str>,
    ) -> Option<&mut PaneBinding> {
        self.machines.iter_mut().find(|m| m.is(name, host_id))
    }

    /// Forgets machines long unused; false once none is left.
    pub(super) fn prune(&mut self, now: Instant) -> bool {
        let shown = self.machines.first().cloned();
        self.machines.retain(|machine| {
            machine.claimed || now.saturating_duration_since(machine.updated_at) < BINDING_TTL
        });
        // A pick ends with the machine it was for.
        self.pinned &= shown
            .zip(self.machines.first())
            .is_some_and(|(before, after)| before.same(after));
        !self.machines.is_empty()
    }

    pub(super) fn last_used(&self) -> Option<Instant> {
        self.machines.iter().map(|m| m.updated_at).max()
    }
}

#[cfg(test)]
mod tests;
