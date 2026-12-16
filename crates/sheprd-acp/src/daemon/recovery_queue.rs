//! Durable storage for undelivered pre-reboot chat recovery prompts.
//!
//! Kept in a dedicated SQLite `meta` key separate from `ChatRecord::queued_prompts`
//! so opening a chat via `WakeChat` (whose live worker starts with its own queue)
//! neither erases undelivered pre-reboot prompts across daemon restarts nor causes
//! reboot recovery to replay prompts already queued on the live worker. Also
//! tracks which specific worker acknowledged the `RebootContinue` prompt so a
//! replacement worker always receives its saved handoff conversation and reboot
//! instructions before any remaining user prompts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::Rejection;
use sheprd_daemon::{
    protocol::{EndpointId, ThreadId},
    store::Store,
};

use super::{Result, server::SharedDaemon};

const META_PENDING_RECOVERY_PROMPTS: &str = "pending_recovery_prompts";

/// Identity of the specific live worker that already acknowledged the
/// `RebootContinue` prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeliveredWorker {
    pub endpoint_id: EndpointId,
    pub pid: Option<u32>,
}

/// Durable delivery state for one chat's undelivered recovery prompts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingRecovery {
    #[serde(default)]
    pub prompts: Vec<String>,
    /// `true` once `try_claim_auto_resume` succeeded for this recovery delivery
    /// so a retry after a mid-delivery disconnect finishes sending remaining
    /// prompts without claiming a second automatic continuation.
    #[serde(default)]
    pub continuation_claimed: bool,
    /// Specific live worker that acknowledged the `RebootContinue` prompt.
    /// A freshly spawned replacement worker does not match and therefore always
    /// receives `final_prompt` (carrying saved handoff history + reboot
    /// instructions) before any remaining user prompts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_worker: Option<DeliveredWorker>,
}

impl PendingRecovery {
    pub(crate) fn is_empty(&self) -> bool {
        self.prompts.is_empty() && !self.continuation_claimed
    }

    fn already_continued_on(&self, live_worker: Option<&DeliveredWorker>) -> bool {
        let (Some(recorded), Some(current)) = (&self.continuation_worker, live_worker) else {
            return false;
        };
        recorded.endpoint_id == current.endpoint_id
            && recorded.pid.is_some()
            && recorded.pid == current.pid
    }
}

fn load_map(store: &Store) -> BTreeMap<ThreadId, PendingRecovery> {
    store
        .get_meta(META_PENDING_RECOVERY_PROMPTS)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_map(store: &Store, map: &BTreeMap<ThreadId, PendingRecovery>) {
    if let Ok(encoded) = serde_json::to_string(map) {
        let _ = store.set_meta(META_PENDING_RECOVERY_PROMPTS, &encoded);
    }
}

/// Durably stashes undelivered pre-reboot `prompts` for `thread_id` if none are
/// already saved, preserving any previously stashed recovery prompts intact.
pub(crate) fn stash(store: &Store, thread_id: ThreadId, prompts: &[String]) {
    if prompts.is_empty() {
        return;
    }
    let mut map = load_map(store);
    if map
        .get(&thread_id)
        .is_some_and(|existing| !existing.prompts.is_empty())
    {
        return;
    }
    map.insert(
        thread_id,
        PendingRecovery {
            prompts: prompts.to_vec(),
            continuation_claimed: false,
            continuation_worker: None,
        },
    );
    save_map(store, &map);
}

/// Returns the undelivered recovery state currently saved for `thread_id`.
pub(crate) fn get(store: &Store, thread_id: &ThreadId) -> PendingRecovery {
    load_map(store).remove(thread_id).unwrap_or_default()
}

/// Returns `true` when `thread_id` still has an unfinished recovery delivery.
pub(crate) fn has(store: &Store, thread_id: &ThreadId) -> bool {
    load_map(store)
        .get(thread_id)
        .is_some_and(|pending| !pending.is_empty())
}

/// Marks an existing stashed prompt list as having claimed this turn's
/// continuation so an interrupted send can resume without hitting the loop
/// breaker.
pub(crate) fn mark_claimed(store: &Store, thread_id: ThreadId, prompts: &[String]) {
    if prompts.is_empty() {
        return;
    }
    let mut map = load_map(store);
    let entry = map.entry(thread_id).or_insert_with(|| PendingRecovery {
        prompts: prompts.to_vec(),
        continuation_claimed: false,
        continuation_worker: None,
    });
    if entry.prompts.is_empty() {
        entry.prompts = prompts.to_vec();
    }
    entry.continuation_claimed = true;
    save_map(store, &map);
}

/// Removes any saved recovery state for `thread_id`.
pub(crate) fn clear(store: &Store, thread_id: &ThreadId) {
    let mut map = load_map(store);
    if map.remove(thread_id).is_some() {
        save_map(store, &map);
    }
}

fn update_entry(store: &Store, thread_id: ThreadId, entry: Option<PendingRecovery>) {
    let mut map = load_map(store);
    match entry {
        Some(pending) if !pending.is_empty() => {
            map.insert(thread_id, pending);
            save_map(store, &map);
        }
        _ => {
            if map.remove(&thread_id).is_some() {
                save_map(store, &map);
            }
        }
    }
}

/// Delivers `reboot_prompt` (unless the exact same live worker already
/// acknowledged it) followed by each undelivered recovery prompt in
/// `pending.prompts`, waiting for each worker Ack and clearing durable storage
/// only once every prompt is accepted.
///
/// Pass `reused_live_worker = Some(...)` only when delivering to an existing
/// live worker; pass `None` when delivering to a freshly spawned worker so a
/// replacement session always receives `reboot_prompt` (with saved handoff
/// history and reboot instructions).
pub(crate) fn deliver_and_record(
    daemon: &SharedDaemon,
    thread_id: ThreadId,
    target_worker: DeliveredWorker,
    reused_live_worker: Option<&DeliveredWorker>,
    reboot_prompt: String,
    pending: &PendingRecovery,
    mut send_prompt_await_ack: impl FnMut(String) -> Result<Option<Rejection>>,
) -> bool {
    let mut continuation_worker = pending.continuation_worker.clone();
    if !pending.already_continued_on(reused_live_worker) {
        if !matches!(send_prompt_await_ack(reboot_prompt), Ok(None)) {
            return false;
        }
        continuation_worker = Some(target_worker);
        if !pending.prompts.is_empty() {
            let state = daemon.lock_state();
            update_entry(
                &state.store,
                thread_id,
                Some(PendingRecovery {
                    prompts: pending.prompts.clone(),
                    continuation_claimed: true,
                    continuation_worker: continuation_worker.clone(),
                }),
            );
        }
    }
    let mut delivered = 0usize;
    for prompt in &pending.prompts {
        if !matches!(send_prompt_await_ack(prompt.clone()), Ok(None)) {
            break;
        }
        delivered += 1;
    }
    let remaining = pending.prompts[delivered..].to_vec();
    let state = daemon.lock_state();
    if remaining.is_empty() {
        update_entry(&state.store, thread_id, None);
        true
    } else {
        update_entry(
            &state.store,
            thread_id,
            Some(PendingRecovery {
                prompts: remaining,
                continuation_claimed: true,
                continuation_worker,
            }),
        );
        false
    }
}
