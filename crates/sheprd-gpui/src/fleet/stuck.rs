//! Fleet computers whose log is stuck: one that refused this computer's
//! changes for being full, or one that has not taken them for
//! [`BEHIND`]. Settings > Fleet warns about them and offers a restart,
//! which loads the daemon's current build, which trims a full log.

use super::{Fleet, Link, Machine, Standing};
use gpui::App;
use std::time::{Duration, Instant};

/// How long a member may stay behind this computer, synced each time,
/// before it counts as stuck.
pub(crate) const BEHIND: Duration = Duration::from_secs(30 * 60);

/// Why a computer's fleet log is stuck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stuck {
    /// It refused changes because its log is full.
    Full,
    /// It has not taken this computer's changes for this long.
    Behind(Duration),
}

impl Link {
    /// Keeps what a sync with a member found: whether it ended level with
    /// this computer (`heads`, its own, against `synced`, this computer's),
    /// and whether a push was refused for a full log (`full`, `None` when
    /// nothing was pushed). Anything but a member starts over.
    pub(super) fn note_progress(
        &mut self,
        heads: &[String],
        synced: &[String],
        full: Option<bool>,
        now: Instant,
    ) {
        if self.standing != Standing::Member {
            self.full = false;
            self.behind_since = None;
            return;
        }
        if let Some(full) = full {
            self.full = full;
        }
        if level(heads, synced) {
            self.behind_since = None;
            self.full = false;
        } else if self.behind_since.is_none() {
            self.behind_since = Some(now);
        }
    }

    /// Whether, and why, this machine's log is stuck.
    pub(crate) fn stuck(&self) -> Option<Stuck> {
        if self.standing != Standing::Member {
            return None;
        }
        if self.full {
            return Some(Stuck::Full);
        }
        // Measured up to the last sync that found it behind, so a member
        // left to the daemon since never ages into a warning.
        let behind = self.last?.saturating_duration_since(self.behind_since?);
        (behind >= BEHIND).then_some(Stuck::Behind(behind))
    }
}

/// Whether two sets of heads are the same, in any order.
fn level(heads: &[String], synced: &[String]) -> bool {
    let mut heads = heads.to_vec();
    let mut synced = synced.to_vec();
    heads.sort_unstable();
    synced.sort_unstable();
    heads == synced
}

impl Fleet {
    /// Leaves `machine`, a member, behind this computer for [`BEHIND`], or
    /// refusing its changes for a full log.
    #[cfg(test)]
    pub(crate) fn set_stuck(cx: &mut App, machine: &str, full: bool) {
        Self::set_link(cx, machine, |link| {
            // Counted back from the last sync, which is all `stuck` reads.
            let now = Instant::now();
            link.full = full;
            link.behind_since = Some(now);
            link.last = Some(now + BEHIND);
        });
    }

    /// The machines reached now whose fleet log is stuck, by id.
    pub(crate) fn stuck(cx: &App) -> Vec<(String, Machine, Stuck)> {
        let Some(fleet) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        let now = Instant::now();
        fleet
            .reached(now)
            .into_iter()
            .filter_map(|(id, machine)| {
                let stuck = fleet.links.get(&id)?.stuck()?;
                Some((id, machine, stuck))
            })
            .collect()
    }
}
