//! Turns audit entries into rows: who drives each machine now, and what they
//! did there.

use super::store::{Counts, Store};
use crate::Result;
use sheprd_machine_broker_client::protocol::{AuditEntry, History, Owner, TurnEnd};
use std::collections::HashMap;

/// How the outcome of `rename_machine` starts, before the name it had.
pub(crate) const RENAMED_FROM: &str = "was ";

struct Open {
    row: i64,
    owner: Owner,
    counts: Counts,
    seen_ms: u64,
    dirty: bool,
}

pub(super) struct Turns {
    store: Store,
    open: HashMap<String, Open>,
}

/// What an entry means for the turn at its machine.
enum Meaning {
    Starts,
    Ends(TurnEnd),
    Counts(fn(&mut Counts) -> &mut u32),
    /// The driver is still there.
    Seen,
}

fn meaning(action: &str) -> Meaning {
    match action {
        "claim" | "claim_image" | "fork" | "received" | "resumed" | "take_over" => Meaning::Starts,
        "disconnected" => Meaning::Ends(TurnEnd::Disconnected),
        "hand_back" => Meaning::Ends(TurnEnd::HandedBack),
        "handoff" => Meaning::Ends(TurnEnd::HandedOff),
        "lease_expired" => Meaning::Ends(TurnEnd::Expired),
        "parked" => Meaning::Ends(TurnEnd::Parked),
        "preempted" => Meaning::Ends(TurnEnd::TakenOver),
        "release" => Meaning::Ends(TurnEnd::Released),
        "agent:exec" => Meaning::Counts(|counts| &mut counts.commands),
        "agent:screenshot" => Meaning::Counts(|counts| &mut counts.screenshots),
        "agent:click" | "agent:drag" | "agent:key" | "agent:scroll" | "agent:type" => {
            Meaning::Counts(|counts| &mut counts.inputs)
        }
        _ => Meaning::Seen,
    }
}

/// Whether the Activity page lists it. Guest calls are only counted.
fn notable(action: &str) -> bool {
    !(action.starts_with("agent:")
        || matches!(action, "hello" | "received" | "renew" | "unwatch" | "watch"))
}

impl Turns {
    pub(super) fn new(store: Store) -> Self {
        Self {
            store,
            open: HashMap::new(),
        }
    }

    pub(super) fn record(&mut self, entry: &AuditEntry) -> Result<()> {
        if notable(&entry.action) {
            self.store.add_event(entry)?;
        }
        let (Some(machine), Some(owner)) = (&entry.machine, &entry.owner) else {
            return Ok(());
        };
        if entry.action == "rename_machine"
            && let Some(before) = entry.outcome.strip_prefix(RENAMED_FROM)
        {
            return self.store.rename(before, machine);
        }
        let at = entry.timestamp_ms;
        match meaning(&entry.action) {
            Meaning::Starts => {
                // Its end was dropped under load, or came from an older path.
                if let Some(missed) = self.open.remove(machine) {
                    self.end(&missed, at, TurnEnd::Released)?;
                }
                let row = self.store.start_turn(machine, owner, at)?;
                self.open.insert(
                    machine.clone(),
                    Open {
                        row,
                        owner: owner.clone(),
                        counts: Counts::default(),
                        seen_ms: at,
                        dirty: false,
                    },
                );
            }
            meaning => {
                // An agent waiting for the machine is not at its turn, so what
                // happens to it leaves the person's alone.
                let Some(open) = self
                    .open
                    .get_mut(machine)
                    .filter(|open| open.owner.id == owner.id)
                else {
                    return Ok(());
                };
                open.seen_ms = open.seen_ms.max(at);
                open.dirty = true;
                match meaning {
                    Meaning::Ends(end) => {
                        if let Some(open) = self.open.remove(machine) {
                            self.end(&open, at, end)?;
                        }
                    }
                    Meaning::Counts(count) => {
                        let count = count(&mut open.counts);
                        *count = count.saturating_add(1);
                    }
                    Meaning::Starts | Meaning::Seen => {}
                }
            }
        }
        Ok(())
    }

    fn end(&mut self, open: &Open, at: u64, end: TurnEnd) -> Result<()> {
        self.store.update_turn(open.row, &open.counts, at)?;
        self.store.end_turn(open.row, at, end)
    }

    /// Writes the counts of turns still going.
    pub(super) fn flush(&mut self) -> Result<()> {
        for open in self.open.values_mut().filter(|open| open.dirty) {
            self.store
                .update_turn(open.row, &open.counts, open.seen_ms)?;
            open.dirty = false;
        }
        Ok(())
    }

    pub(super) fn query(
        &mut self,
        since_ms: Option<u64>,
        until_ms: Option<u64>,
        limit: usize,
    ) -> Result<History> {
        self.flush()?;
        self.store.query(since_ms, until_ms, limit)
    }

    pub(super) fn prune(&mut self, now_ms: u64) -> Result<()> {
        self.store.prune(now_ms)
    }

    /// Ends the turns still going: their leases end with the broker.
    pub(super) fn finish(&mut self, now_ms: u64) -> Result<()> {
        for (_, open) in std::mem::take(&mut self.open) {
            self.end(&open, now_ms, TurnEnd::Interrupted)?;
        }
        Ok(())
    }
}
