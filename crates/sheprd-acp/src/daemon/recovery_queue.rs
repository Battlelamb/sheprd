//! Durable storage for undelivered pre-reboot chat recovery prompts.
//!
//! Kept in a dedicated SQLite `meta` key separate from `ChatRecord::queued_prompts`
//! so opening a chat via `WakeChat` (whose live worker starts with its own queue)
//! neither erases undelivered pre-reboot prompts across daemon restarts nor causes
//! reboot recovery to replay prompts already queued on the live worker. Also
//! tracks which specific worker acknowledged the `RebootContinue` prompt so a
//! replacement worker always receives its saved handoff conversation and reboot
//! instructions before any remaining user prompts.

use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    thread,
};

use serde::{Deserialize, Serialize};
use sheprd_chat_protocol::Rejection;
use sheprd_daemon::{
    protocol::{EndpointId, RunState, ThreadId},
    store::Store,
};

use super::{
    Result,
    chat::{ChatWorkerHandle, build_handoff_fallback},
    revival::build_reboot_continue_prompt,
    server::SharedDaemon,
};

const META_PENDING_RECOVERY_PROMPTS: &str = "pending_recovery_prompts";

/// Result of attempting to deliver recovery prompts to a chat worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome {
    /// Every required prompt was accepted and acknowledged by the worker.
    Completed,
    /// The worker is alive and healthy, but rejected a prompt (e.g., `QueueFull`).
    /// Callers MUST keep the worker alive and let remaining prompts retry later.
    Deferred,
    /// The worker disconnected or timed out waiting for an Ack.
    TransportFailed,
}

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

/// Returns `true` when startup recovery has already approved and claimed this
/// turn's delivery and deferred prompts remain waiting for worker queue space.
pub(crate) fn has_claimed(store: &Store, thread_id: &ThreadId) -> bool {
    load_map(store)
        .get(thread_id)
        .is_some_and(|pending| pending.continuation_claimed && !pending.prompts.is_empty())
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
) -> DeliveryOutcome {
    let mut continuation_worker = pending.continuation_worker.clone();
    if !pending.already_continued_on(reused_live_worker) {
        match send_prompt_await_ack(reboot_prompt) {
            Ok(None) => {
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
            Ok(Some(_rejected)) => return DeliveryOutcome::Deferred,
            Err(_) => return DeliveryOutcome::TransportFailed,
        }
    }
    let mut delivered = 0usize;
    let mut deferred = false;
    for prompt in &pending.prompts {
        match send_prompt_await_ack(prompt.clone()) {
            Ok(None) => delivered += 1,
            Ok(Some(_rejected)) => {
                deferred = true;
                break;
            }
            Err(_) => break,
        }
    }
    let remaining = pending.prompts[delivered..].to_vec();
    let state = daemon.lock_state();
    if remaining.is_empty() {
        update_entry(&state.store, thread_id, None);
        DeliveryOutcome::Completed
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
        if deferred {
            DeliveryOutcome::Deferred
        } else {
            DeliveryOutcome::TransportFailed
        }
    }
}

static ACTIVE_RECOVERY_FLUSHES: LazyLock<Mutex<HashSet<ThreadId>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct FlushSlotGuard(ThreadId);

impl Drop for FlushSlotGuard {
    fn drop(&mut self) {
        ACTIVE_RECOVERY_FLUSHES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Spawns a non-blocking background attempt to deliver any remaining deferred
/// recovery prompts once a healthy live worker frees queue space or goes idle.
pub(crate) fn spawn_deferred_flush(
    daemon: Arc<SharedDaemon>,
    thread_id: ThreadId,
    live_handle: Arc<ChatWorkerHandle>,
) {
    if !daemon.auto_continue_on_reboot {
        return;
    }
    {
        let mut active = ACTIVE_RECOVERY_FLUSHES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !active.insert(thread_id) {
            return;
        }
    }
    if thread::Builder::new()
        .name(format!("daemon-flush-recovery-{thread_id}"))
        .spawn(move || {
            let _slot = FlushSlotGuard(thread_id);
            if daemon.is_shutting_down() || !daemon.auto_continue_on_reboot {
                return;
            }
            let _launch_guard = daemon.claim_chat_launch(thread_id);
            let (record, pending) = {
                let state = daemon.lock_state();
                if !state
                    .chats
                    .get(&thread_id)
                    .is_some_and(|h| h.connection_id == live_handle.connection_id)
                {
                    return;
                }
                let Some(record) = state
                    .store
                    .get_chat(&thread_id)
                    .ok()
                    .flatten()
                    .filter(|rec| {
                        !rec.archived && rec.auto_continue && rec.run_state != RunState::Blocked
                    })
                else {
                    return;
                };
                let pending = get(&state.store, &thread_id);
                if !pending.continuation_claimed || pending.prompts.is_empty() {
                    return;
                }
                (record, pending)
            };
            let live_worker = DeliveredWorker {
                endpoint_id: record.endpoint_id.clone(),
                pid: live_handle.pid,
            };
            let confirmed_sid = live_handle.confirmed_session_id();
            let needs_handoff = match record.session_id.as_deref() {
                Some(expected) => confirmed_sid.as_deref() != Some(expected),
                None => true,
            };
            let handoff_ctx = if needs_handoff {
                build_handoff_fallback(
                    &record.thread_id,
                    record.agent,
                    daemon.threads_dir.as_deref(),
                )
            } else {
                None
            };
            let reboot_prompt = build_reboot_continue_prompt(
                daemon.previous_shutdown_kind,
                &record,
                handoff_ctx.as_deref(),
            );
            // Leave the live worker's reported `run_state` untouched; the
            // running `ChatObserver` streams its authoritative state updates.
            let _ = deliver_and_record(
                &daemon,
                thread_id,
                live_worker.clone(),
                Some(&live_worker),
                reboot_prompt,
                &pending,
                |text| live_handle.send_prompt_await_ack(text),
            );
        })
        .is_err()
    {
        ACTIVE_RECOVERY_FLUSHES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&thread_id);
    }
}
