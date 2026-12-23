//! Joining a fleet whose history is too large for one `fleet apply`: with
//! no fleet yet, the history of each fleet being handed over is kept as
//! far as it arrived, saved in `fleet/joining/` (`store`), and answered
//! from (`Fleet::apply`) so the member sends the rest. Kept per fleet, so
//! two members handing over different fleets at once never take or
//! overwrite each other's history, and at most [`MAX_FLEETS`] at once.
//! None grants anything until it admits this computer, or shares it as a
//! host the fleet holds; then it becomes the log and the rest are dropped.

use super::{Error, Fleet, Inner, Result, Scrubbed, checkpoint, store};
use crate::control::fleet::{Body, FleetId, Log, Op, OpId, sync};
use std::{collections::BTreeMap, sync::atomic::Ordering};

/// Histories kept at once; past it, the one touched longest ago goes.
pub(crate) const MAX_FLEETS: usize = 4;

/// The history of one fleet being joined.
#[derive(Debug)]
pub(crate) struct Joining {
    pub(crate) log: Log,
    /// When an operation last arrived for it, or the daemon loaded it.
    pub(crate) touched_ms: u64,
    /// Retained `Body::Admit` operations received alongside a pruned
    /// checkpoint snapshot while joining, so delayed joins still verify the
    /// joiner's own signature.
    pub(crate) admissions: Vec<Op>,
}

/// The fleet `op` belongs to: the one it founds, or the one it names.
pub(crate) fn fleet_of(op: &Op) -> FleetId {
    match op.body() {
        Body::Found(_) => FleetId(op.id().0),
        _ => op.unsigned().fleet,
    }
}

/// Operations and an optional pruned checkpoint belonging to one fleet.
#[derive(Default)]
struct FleetParts {
    checkpoint: Option<(Op, Vec<u8>)>,
    admissions: Vec<Op>,
    links: Vec<Op>,
    rotations: Vec<Op>,
    host_removals: Vec<Op>,
    host_removal_keys: Vec<[u8; 33]>,
    ops: Vec<Op>,
}

impl Fleet {
    /// Adds `ops` to the histories `inner` keeps of the fleets they belong
    /// to, with no log yet. The first history that admits this computer,
    /// or shares it as a host and holds `caller`, the heads of the member
    /// handing it over, is the log, returned with how many of its
    /// operations were refused; the others are dropped. `None` while none
    /// does. Answers are cut by bytes, so a share's `HostAdd` may arrive
    /// before the `Access` denials signed with it: a shared host waits for
    /// the caller's whole log, or it would let in computers left out. A history taken because it shares this computer is recorded
    /// (`fleet/hosted`), so only such a computer ever acts as a host
    /// without being a member. Blocking.
    pub(super) fn join_parts(
        &self,
        inner: &mut Inner,
        checkpoint: Option<sync::DecodedCheckpoint>,
        ops: Vec<Op>,
        caller: &[OpId],
        rejoin: Option<FleetId>,
        now_ms: u64,
    ) -> Result<Option<(Log, usize)>> {
        let mut by_fleet: BTreeMap<FleetId, FleetParts> = BTreeMap::new();
        if let Some(sync::DecodedCheckpoint {
            op: cp,
            state,
            admissions,
            links,
            rotations,
            host_removals,
            host_removal_keys,
        }) = checkpoint
        {
            let fleet = cp.unsigned().fleet;
            let entry = by_fleet.entry(fleet).or_default();
            entry.checkpoint = Some((cp, state));
            entry.admissions = admissions;
            entry.links = links;
            entry.rotations = rotations;
            entry.host_removals = host_removals;
            entry.host_removal_keys = host_removal_keys;
        }
        for op in ops {
            by_fleet.entry(fleet_of(&op)).or_default().ops.push(op);
        }
        let mut refused = BTreeMap::new();
        let mut approve_host = None;
        for (
            fleet,
            FleetParts {
                checkpoint,
                admissions,
                links,
                rotations,
                host_removals,
                host_removal_keys,
                ops,
            },
        ) in by_fleet
        {
            let explicit_host = rejoin == Some(fleet);
            let blocked = inner
                .scrubbed
                .is_some_and(|scrubbed| scrubbed.blocks_host(fleet));
            if blocked && !explicit_host {
                refused.insert(fleet, ops.len() + usize::from(checkpoint.is_some()));
                continue;
            }
            let count = ops.len() + usize::from(checkpoint.is_some());
            let prev = inner.joining.remove(&fleet);
            let mut kept_admissions = prev
                .as_ref()
                .map(|j| j.admissions.clone())
                .unwrap_or_default();
            let kept = prev.map(|joining| joining.log);
            let proofs = crate::control::fleet::CheckpointProofs {
                links: &links,
                rotations: &rotations,
                host_removals: &host_removals,
                host_removal_keys: &host_removal_keys,
            };
            let offered = checkpoint.as_ref().map(|(op, _)| op.clone());
            let ours = kept.as_ref().and_then(|log| log.root().map(Op::id));
            match join(kept, checkpoint, proofs, ops, now_ms) {
                Ok((log, failed, refusal)) => {
                    if let (Some(offered), Some(refusal)) = (offered, refusal) {
                        self.split.log(&offered, ours, &refusal, now_ms);
                    }
                    refused.insert(fleet, failed);
                    if explicit_host && blocked {
                        approve_host = Some(fleet);
                    }
                    extend_unique(
                        &mut kept_admissions,
                        admissions,
                        sync::MAX_CHECKPOINT_ADMISSIONS,
                    );
                    inner.joining.insert(
                        fleet,
                        Joining {
                            log,
                            touched_ms: now_ms,
                            admissions: kept_admissions,
                        },
                    );
                }
                // Nothing that founds or checkpoints it, here or kept: dropped.
                Err(Error::NotAdmitted) => {
                    refused.insert(fleet, count);
                }
                Err(error) => return Err(error),
            }
        }
        while inner.joining.len() > MAX_FLEETS {
            let Some(oldest) = inner
                .joining
                .iter()
                .min_by_key(|(_, joining)| joining.touched_ms)
                .map(|(fleet, _)| *fleet)
            else {
                break;
            };
            inner.joining.remove(&oldest);
        }
        let admitted = inner
            .joining
            .iter()
            .filter(|(fleet, _)| {
                !inner
                    .scrubbed
                    .is_some_and(|scrubbed| scrubbed.blocks_member(**fleet))
            })
            .find(|(_, joining)| {
                sync::admits_with_evidence(&joining.log, &self.me, &joining.admissions)
            })
            .map(|(fleet, _)| (*fleet, false));
        let shared = || {
            inner
                .joining
                .iter()
                .filter(|(fleet, _)| {
                    rejoin == Some(**fleet)
                        || !inner
                            .scrubbed
                            .is_some_and(|scrubbed| scrubbed.blocks_host(**fleet))
                })
                .find(|(_, joining)| {
                    !caller.is_empty()
                        && caller.iter().all(|head| joining.log.get(head).is_some())
                        && self
                            .host
                            .is_some_and(|host| sync::shares(&joining.log, &host))
                })
                .map(|(fleet, _)| (*fleet, true))
        };
        let Some((fleet, hosted)) = admitted.or_else(shared) else {
            if let Some(fleet) = approve_host
                && inner.joining.contains_key(&fleet)
            {
                let next = Scrubbed::ExceptHost(fleet);
                if let Err(error) = store::save_scrubbed(&self.state_dir, next) {
                    inner.joining.remove(&fleet);
                    return Err(error);
                }
                inner.scrubbed = Some(next);
            }
            return Ok(None);
        };
        let Some(joining) = inner.joining.remove(&fleet) else {
            return Ok(None);
        };
        inner.joining.clear();
        if hosted {
            store::save_hosted(&self.state_dir, &fleet.to_string())?;
            self.hosted.store(true, Ordering::SeqCst);
        }
        checkpoint::merge_admissions(inner, &joining.log, joining.admissions);
        Ok(Some((
            joining.log,
            refused.get(&fleet).copied().unwrap_or(0),
        )))
    }
}

fn extend_unique(target: &mut Vec<Op>, incoming: Vec<Op>, limit: usize) {
    for op in incoming {
        if target.len() < limit && !target.iter().any(|existing| existing.id() == op.id()) {
            target.push(op);
        }
    }
}

/// The history of a fleet being joined, `joining` so far with an optional
/// `checkpoint` and `ops` added: a founding operation or checkpoint snapshot
/// starts it anew when none is held, and with neither there is nothing to join
/// (`Error::NotAdmitted`). Also says how much was refused, and why the
/// checkpoint was, if it was.
fn join(
    joining: Option<Log>,
    checkpoint: Option<(Op, Vec<u8>)>,
    proofs: crate::control::fleet::CheckpointProofs<'_>,
    mut ops: Vec<Op>,
    now_ms: u64,
) -> Result<(Log, usize, Option<crate::control::fleet::Error>)> {
    let found = ops
        .iter()
        .position(|op| matches!(op.body(), Body::Found(_)));
    let mut refused = 0usize;
    let mut refusal = None;
    let mut log = match (joining, found, checkpoint) {
        (Some(log), Some(found), _) if log.fleet().0 == ops[found].id().0 => {
            ops.swap_remove(found);
            log
        }
        (_, Some(found), _) => Log::found(ops.swap_remove(found))?,
        (Some(mut log), None, Some((cp, state))) => {
            if let Err(error) = log.adopt_checkpoint_with_proofs(cp, &state, proofs, now_ms) {
                refused += 1;
                refusal = Some(error);
            }
            log
        }
        (None, None, Some((cp, state))) => Log::from_checkpoint_with_proofs(cp, &state, proofs)?,
        (Some(log), None, None) => log,
        (None, None, None) => return Err(Error::NotAdmitted),
    };
    refused += log
        .insert_all(ops, now_ms)
        .iter()
        .filter(|(_, result)| result.is_err())
        .count();
    Ok((log, refused, refusal))
}
