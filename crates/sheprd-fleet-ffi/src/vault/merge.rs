//! Rebuild the private Replica trees from the phone's sealed local history.
//! Only authenticated open results belong in updates. Keep proposals in the
//! phone's approval queue, separate from the versions accepted into history.

use super::{Opened, valid_id};
use crate::{Error, Result, call::answer};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sheprd_credentials::vault::{
    self, Applied, DeliveryRecord, EntryUpdate, Member, ProposalReason, ReceiptVerifier, Rejection,
    Replica, Revocation, Role, Route, Version,
};
use sheprd_remote_control::control::vault::sync::{MAX_PULL_ENVELOPES, MAX_SENDERS};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Merge {
    replica_state: State,
    members: Vec<Peer>,
    updates: Vec<Opened>,
    now_secs: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    id: String,
    #[serde(deserialize_with = "role")]
    role: Role,
    /// Trusted SEC1 P-256 key from the computer's fleet record.
    device_key_b64: Option<String>,
}

fn role<'de, D: Deserializer<'de>>(de: D) -> Result<Role, D::Error> {
    match String::deserialize(de)?.as_str() {
        "phone" => Ok(Role::Phone),
        "desktop" => Ok(Role::Desktop),
        "headless" => Ok(Role::Headless),
        _ => Err(serde::de::Error::custom("invalid vault role")),
    }
}

fn write_role<S: Serializer>(role: &Role, ser: S) -> Result<S::Ok, S::Error> {
    ser.serialize_str(match role {
        Role::Phone => "phone",
        Role::Desktop => "desktop",
        Role::Headless => "headless",
    })
}

#[derive(Debug, Serialize, Deserialize)]
struct State {
    me: String,
    #[serde(default)]
    entries: Vec<Stored>,
    #[serde(default)]
    revocations: Vec<Revocation>,
    #[serde(default)]
    deliveries: Vec<StoredDelivery>,
    // Derived afresh, never used to decide what to apply.
    #[serde(skip_deserializing)]
    winners: BTreeMap<String, Version>,
}

// Preserve the author's role at acceptance, including for removed members.
// New updates always use the active members provided by the fleet.
#[derive(Debug, Serialize, Deserialize)]
struct Stored {
    #[serde(deserialize_with = "role", serialize_with = "write_role")]
    role: Role,
    update: EntryUpdate,
}

#[derive(Serialize)]
struct Proposal<'a> {
    from: &'a str,
    reason: &'static str,
    update: &'a EntryUpdate,
}

#[derive(Serialize)]
struct Rejected {
    entry_id: String,
    reason: String,
}

#[derive(Serialize)]
struct Merged<'a> {
    replica_state: State,
    applied: usize,
    proposals: Vec<Proposal<'a>>,
    rejected: Vec<Rejected>,
}

// Replay still works after removal or rotation. The historical key verifies
// only its own saved record, never a new delivery from the network.
#[derive(Debug, Serialize, Deserialize)]
struct StoredDelivery {
    #[serde(flatten)]
    record: DeliveryRecord,
    device_key_b64: String,
}

struct Receipts(BTreeMap<String, VerifyingKey>);

impl ReceiptVerifier for Receipts {
    fn verify(&self, computer: &str, payload: &[u8], receipt: &str) -> bool {
        let Some(key) = self.0.get(computer) else {
            return false;
        };
        let Ok(bytes) = super::decode(receipt, 64) else {
            return false;
        };
        Signature::from_slice(&bytes).is_ok_and(|sig| key.verify(payload, &sig).is_ok())
    }
}

fn roster(peers: Vec<Peer>) -> Result<(BTreeMap<String, Member>, Receipts)> {
    if peers.len() > MAX_SENDERS {
        return Err(Error::Bounds);
    }
    let mut members = BTreeMap::new();
    let mut keys = BTreeMap::new();
    for Peer {
        id,
        role,
        device_key_b64,
    } in peers
    {
        if !valid_id(&id) || members.contains_key(&id) {
            return Err(Error::Bounds);
        }
        if role != Role::Phone
            && let Some(key) = device_key_b64
        {
            let key = VerifyingKey::from_sec1_bytes(&super::decode(&key, 65)?)
                .map_err(|_| vault::Error::InvalidPublicKey)?;
            keys.insert(id.clone(), key);
        }
        members.insert(id.clone(), Member { id, role });
    }
    Ok((members, Receipts(keys)))
}

fn apply(
    replica: &mut Replica,
    me: &Member,
    from: &Member,
    update: &EntryUpdate,
) -> Result<Applied, Rejection> {
    // Check even staged proposals, before the tree computes parent + 1.
    let parent = update.parent.as_ref().map_or(0, |p| p.counter);
    if parent.checked_add(1) != Some(update.version.counter) {
        return Err(Rejection::CounterSkip);
    }
    if update.body.scope().is_some() && vault::route_update(update, None, me) != Route::Send {
        return Err(Rejection::NotEntitled);
    }
    replica.apply(from, update.clone())
}

impl State {
    fn restore(&mut self, me: &Member) -> Result<(Replica, BTreeMap<String, Revocation>)> {
        let mut replica = Replica::new(me.clone());
        let mut revoked = BTreeMap::new();
        for r in self.revocations.drain(..) {
            let author = Member {
                id: r.version.member.clone(),
                role: Role::Phone,
            };
            replica
                .revoke(&author, r.clone())
                .map_err(|_| Error::Damaged)?;
            revoked.insert(r.entry_id.clone(), r);
        }
        for stored in &self.entries {
            let from = Member {
                id: stored.update.version.member.clone(),
                role: stored.role,
            };
            match apply(&mut replica, me, &from, &stored.update) {
                Ok(Applied::Applied | Applied::Waiting) => {}
                // Replaying in version order can show a historical name
                // before a later rename freed it. This version was already
                // accepted locally. New proposals never take this path.
                Ok(Applied::Staged)
                    if replica
                        .proposals()
                        .first()
                        .is_some_and(|p| p.reason == ProposalReason::NameConflict) =>
                {
                    if !matches!(replica.accept_proposal(0), Some(Ok(Applied::Applied))) {
                        return Err(Error::Damaged);
                    }
                }
                _ => return Err(Error::Damaged),
            }
        }
        Ok((replica, revoked))
    }

    fn merge_deliveries(
        &mut self,
        replica: &mut Replica,
        receipts: &Receipts,
        deliveries: Vec<DeliveryRecord>,
        mut reject: impl FnMut(&str, Rejection),
    ) -> Result<usize> {
        let mut applied = 0;
        let mut historical = BTreeMap::new();
        for stored in &self.deliveries {
            let record = &stored.record;
            let key = VerifyingKey::from_sec1_bytes(&super::decode(&stored.device_key_b64, 65)?)
                .map_err(|_| Error::Damaged)?;
            let verifier = Receipts(BTreeMap::from([(record.computer.clone(), key)]));
            replica
                .deliveries
                .merge(record.clone(), &verifier)
                .map_err(|_| Error::Damaged)?;
            historical.insert(
                record.receipt.as_deref().ok_or(Error::Damaged)?,
                &stored.device_key_b64,
            );
        }
        for record in deliveries {
            let id = record.entry_id.clone();
            match replica.deliveries.merge(record, receipts) {
                Ok(changed) => applied += usize::from(changed),
                Err(reason) => reject(&id, reason),
            }
        }
        self.deliveries = replica
            .deliveries
            .records()
            .map(|record| {
                let device_key_b64 =
                    match historical.get(record.receipt.as_deref().ok_or(Error::Damaged)?) {
                        Some(encoded) => (*encoded).clone(),
                        None => {
                            let key = receipts.0.get(&record.computer).ok_or(Error::Damaged)?;
                            STANDARD.encode(key.to_sec1_point(true).as_bytes())
                        }
                    };
                Ok(StoredDelivery {
                    record: record.clone(),
                    device_key_b64,
                })
            })
            .collect::<Result<_>>()?;

        Ok(applied)
    }
}

impl Merge {
    pub(crate) fn merge(self) -> Result<Vec<u8>> {
        let (members, receipts) = roster(self.members)?;
        let mut state = self.replica_state;
        let me = members.get(&state.me).ok_or(Error::Bounds)?;
        let mut applied = 0;
        let mut rejected = Vec::new();
        let mut reject = |id: &str, reason: Rejection| {
            rejected.push(Rejected {
                entry_id: id.to_owned(),
                reason: reason.to_string(),
            });
        };

        if self.updates.len() > MAX_PULL_ENVELOPES
            || self
                .updates
                .iter()
                .any(|u| u.payload.entries.len() > vault::MAX_ENTRIES)
        {
            return Err(Error::Bounds);
        }
        let mut entries = Vec::new();
        let mut revocations = Vec::new();
        let mut deliveries = Vec::new();
        for opened in self.updates {
            let payload = opened.payload;
            let Some(from) = members.get(&opened.sender_member_id) else {
                for id in payload
                    .entries
                    .iter()
                    .map(|e| &e.entry_id)
                    .chain(payload.revocations.iter().map(|r| &r.entry_id))
                    .chain(payload.deliveries.iter().map(|r| &r.entry_id))
                {
                    reject(id, Rejection::AuthorMismatch);
                }
                continue;
            };
            entries.extend(payload.entries.into_iter().map(|e| (from, e)));
            revocations.extend(payload.revocations.into_iter().map(|r| (from, r)));
            deliveries.extend(payload.deliveries);
        }

        let (mut replica, mut revoked) = state.restore(me)?;
        revocations.sort_by(|(_, a), (_, b)| a.version.cmp(&b.version));
        for (from, r) in revocations {
            // Only a phone can narrow a scope for another computer.
            if from.id != r.version.member || from.role != Role::Phone || me.role == Role::Phone {
                reject(&r.entry_id, Rejection::NotEntitled);
                continue;
            }
            if revoked
                .get(&r.entry_id)
                .is_some_and(|old| old.version >= r.version)
                || replica
                    .tree(&r.entry_id)
                    .and_then(|t| t.winner())
                    .is_some_and(|old| old.version > r.version)
            {
                continue;
            }
            match replica.revoke(from, r.clone()) {
                Ok(()) => {
                    revoked.insert(r.entry_id.clone(), r);
                    applied += 1;
                }
                Err(reason) => reject(&r.entry_id, reason),
            }
        }
        state
            .entries
            .retain(|s| replica.tree(&s.update.entry_id).is_some());

        entries.sort_by(|(_, a), (_, b)| (&a.version, &a.entry_id).cmp(&(&b.version, &b.entry_id)));
        // VersionTree queues an orphan until its parent arrives. Do not
        // persist two different waiting children with the same version.
        let mut seen = BTreeMap::new();
        for (index, stored) in state.entries.iter().enumerate() {
            seen.insert(
                (
                    stored.update.entry_id.clone(),
                    stored.update.version.clone(),
                ),
                index,
            );
        }
        for (from, update) in entries {
            let key = (update.entry_id.clone(), update.version.clone());
            if let Some(&index) = seen.get(&key) {
                if update.version.member != from.id {
                    reject(&update.entry_id, Rejection::AuthorMismatch);
                } else if state.entries[index].update != update {
                    reject(&update.entry_id, Rejection::Equivocation);
                }
                continue;
            }
            match apply(&mut replica, me, from, &update) {
                Ok(result @ (Applied::Applied | Applied::Waiting)) => {
                    applied += usize::from(result == Applied::Applied);
                    seen.insert(key, state.entries.len());
                    state.entries.push(Stored {
                        role: from.role,
                        update,
                    });
                }
                Ok(Applied::Staged | Applied::Duplicate | Applied::Revoked) => {}
                Err(reason) => reject(&update.entry_id, reason),
            }
        }

        applied += state.merge_deliveries(&mut replica, &receipts, deliveries, reject)?;

        replica.prune(self.now_secs);
        state.revocations = revoked
            .into_values()
            .filter(|r| self.now_secs.saturating_sub(r.at) <= vault::TOMBSTONE_TTL_SECS)
            .collect();
        state
            .entries
            .retain(|s| replica.tree(&s.update.entry_id).is_some());
        state.entries.sort_by(|a, b| {
            (&a.update.version, &a.update.entry_id).cmp(&(&b.update.version, &b.update.entry_id))
        });
        state.winners = replica
            .winners()
            .map(|e| (e.entry_id.clone(), e.version.clone()))
            .collect();
        let proposals = replica
            .proposals()
            .iter()
            .map(|p| Proposal {
                from: &p.from,
                reason: match p.reason {
                    ProposalReason::FromDesktop => "from_desktop",
                    ProposalReason::NameConflict => "name_conflict",
                },
                update: &p.update,
            })
            .collect();
        answer(Merged {
            replica_state: state,
            applied,
            proposals,
            rejected,
        })
    }
}
