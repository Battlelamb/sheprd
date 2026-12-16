//! Durable storage for undelivered pre-reboot chat recovery prompts.
//!
//! Kept in a dedicated SQLite `meta` key separate from `ChatRecord::queued_prompts`
//! so opening a chat via `WakeChat` (whose live worker starts with its own queue)
//! neither erases undelivered pre-reboot prompts across daemon restarts nor causes
//! reboot recovery to replay prompts already queued on the live worker. Also
//! tracks whether the turn's automatic continuation was already claimed or sent
//! so an interrupted delivery can finish on retry without consuming another
//! loop-breaker claim or duplicating `RebootContinue`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sheprd_daemon::{protocol::ThreadId, store::Store};

use super::{chat::ChatWorkerHandle, server::SharedDaemon};

const META_PENDING_RECOVERY_PROMPTS: &str = "pending_recovery_prompts";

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
    /// `true` once the `RebootContinue` prompt itself was delivered, so a retry
    /// sends only the remaining unsent user prompts.
    #[serde(default)]
    pub continuation_sent: bool,
}

impl PendingRecovery {
    pub(crate) fn is_empty(&self) -> bool {
        self.prompts.is_empty() && !self.continuation_claimed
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
            continuation_sent: false,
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
        continuation_sent: false,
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

/// Delivers `reboot_prompt` (unless already sent on an earlier partial attempt)
/// followed by each undelivered recovery prompt in `pending.prompts`, clearing
/// durable storage only once every prompt send succeeds.
pub(crate) fn deliver_and_record(
    daemon: &SharedDaemon,
    thread_id: ThreadId,
    handle: &ChatWorkerHandle,
    reboot_prompt: String,
    pending: &PendingRecovery,
) -> bool {
    let mut continuation_sent = pending.continuation_sent;
    if !continuation_sent {
        if handle.send_prompt(reboot_prompt).is_err() {
            return false;
        }
        continuation_sent = true;
        if !pending.prompts.is_empty() {
            let state = daemon.lock_state();
            update_entry(
                &state.store,
                thread_id,
                Some(PendingRecovery {
                    prompts: pending.prompts.clone(),
                    continuation_claimed: true,
                    continuation_sent: true,
                }),
            );
        }
    }
    let mut delivered = 0usize;
    for prompt in &pending.prompts {
        if handle.send_prompt(prompt.clone()).is_err() {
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
                continuation_sent,
            }),
        );
        false
    }
}
