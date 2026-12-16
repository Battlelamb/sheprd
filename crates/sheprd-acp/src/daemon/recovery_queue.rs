//! Durable storage for undelivered pre-reboot chat recovery prompts.
//!
//! Kept in a dedicated SQLite `meta` key separate from `ChatRecord::queued_prompts`
//! so opening a chat via `WakeChat` (whose live worker starts with its own queue)
//! neither erases undelivered pre-reboot prompts across daemon restarts nor causes
//! reboot recovery to replay prompts already queued on the live worker.

use std::collections::BTreeMap;

use sheprd_daemon::{protocol::ThreadId, store::Store};

use super::{chat::ChatWorkerHandle, server::SharedDaemon};

const META_PENDING_RECOVERY_PROMPTS: &str = "pending_recovery_prompts";

fn load_map(store: &Store) -> BTreeMap<ThreadId, Vec<String>> {
    store
        .get_meta(META_PENDING_RECOVERY_PROMPTS)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_map(store: &Store, map: &BTreeMap<ThreadId, Vec<String>>) {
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
        .is_some_and(|existing| !existing.is_empty())
    {
        return;
    }
    map.insert(thread_id, prompts.to_vec());
    save_map(store, &map);
}

/// Returns the undelivered recovery prompts currently saved for `thread_id`.
pub(crate) fn get(store: &Store, thread_id: &ThreadId) -> Vec<String> {
    load_map(store).remove(thread_id).unwrap_or_default()
}

/// Returns `true` when `thread_id` still has undelivered recovery prompts saved.
pub(crate) fn has(store: &Store, thread_id: &ThreadId) -> bool {
    load_map(store)
        .get(thread_id)
        .is_some_and(|prompts| !prompts.is_empty())
}

/// Removes any saved recovery prompts for `thread_id`.
pub(crate) fn clear(store: &Store, thread_id: &ThreadId) {
    let mut map = load_map(store);
    if map.remove(thread_id).is_some() {
        save_map(store, &map);
    }
}

/// Replaces the saved recovery prompts for `thread_id` (clearing the entry when
/// `remaining` is empty).
fn replace(store: &Store, thread_id: ThreadId, remaining: Vec<String>) {
    let mut map = load_map(store);
    if remaining.is_empty() {
        if map.remove(&thread_id).is_some() {
            save_map(store, &map);
        }
    } else {
        map.insert(thread_id, remaining);
        save_map(store, &map);
    }
}

/// Delivers `reboot_prompt` followed by each undelivered recovery prompt in
/// `pending_prompts` to `handle`, removing prompts from durable storage only
/// after their send succeeds.
pub(crate) fn deliver_and_record(
    daemon: &SharedDaemon,
    thread_id: ThreadId,
    handle: &ChatWorkerHandle,
    reboot_prompt: String,
    pending_prompts: &[String],
) -> bool {
    if handle.send_prompt(reboot_prompt).is_err() {
        return false;
    }
    let mut delivered = 0usize;
    for prompt in pending_prompts {
        if handle.send_prompt(prompt.clone()).is_err() {
            break;
        }
        delivered += 1;
    }
    let remaining = pending_prompts[delivered..].to_vec();
    let state = daemon.lock_state();
    replace(&state.store, thread_id, remaining);
    delivered == pending_prompts.len()
}
