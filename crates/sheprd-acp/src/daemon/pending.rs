//! Durable pre-launch idempotency claims for `CreateChat` and `SpawnTerminal`.
//!
//! Persisted in SQLite `meta` before spawning detached workers/holders and
//! cleared once the final `command_receipts` row commits, so crash-and-retry of
//! the same [`CommandId`] reuses the original IDs and finishes any unacknowledged
//! startup commands instead of spawning duplicates or dropping the user's task.

use std::{collections::BTreeMap, result::Result as StdResult};

use serde::{Deserialize, Serialize};
use sheprd_daemon::{
    boot::BootId,
    protocol::{CommandId, EndpointId, RpcError, RpcErrorCode, TerminalId, ThreadId},
    store::Store,
};

const META_PENDING_CREATES: &str = "pending_creates";
const MAX_PENDING_CREATES: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PendingChatClaim {
    pub thread_id: ThreadId,
    pub endpoint_id: EndpointId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<BootId>,
    #[serde(default)]
    pub auto_accept_acked: bool,
    #[serde(default)]
    pub mode_acked: bool,
    #[serde(default)]
    pub model_acked: bool,
    #[serde(default)]
    pub prompt_acked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum PendingCreate {
    Chat(PendingChatClaim),
    Terminal { terminal_id: TerminalId },
}

fn load_pending_creates(store: &Store) -> BTreeMap<String, PendingCreate> {
    store
        .get_meta(META_PENDING_CREATES)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_pending_creates(
    store: &Store,
    pending: &BTreeMap<String, PendingCreate>,
) -> StdResult<(), RpcError> {
    let encoded = serde_json::to_string(pending).map_err(internal_err)?;
    store
        .set_meta(META_PENDING_CREATES, &encoded)
        .map_err(internal_err)
}

pub(super) fn claim_pending_chat(
    store: &Store,
    command_id: CommandId,
    boot_id: &BootId,
) -> StdResult<(PendingChatClaim, bool), RpcError> {
    let key = command_id.0.to_string();
    let mut pending = load_pending_creates(store);
    if let Some(PendingCreate::Chat(claim)) = pending.get(&key) {
        return Ok((claim.clone(), true));
    }
    if pending.len() >= MAX_PENDING_CREATES
        && let Some(oldest) = pending.keys().next().cloned()
    {
        pending.remove(&oldest);
    }
    let claim = PendingChatClaim {
        thread_id: ThreadId::random(),
        endpoint_id: EndpointId::random(),
        worker_pid: None,
        boot_id: Some(boot_id.clone()),
        auto_accept_acked: false,
        mode_acked: false,
        model_acked: false,
        prompt_acked: false,
    };
    pending.insert(key, PendingCreate::Chat(claim.clone()));
    save_pending_creates(store, &pending)?;
    Ok((claim, false))
}

pub(super) fn update_pending_chat(
    store: &Store,
    command_id: CommandId,
    claim: &PendingChatClaim,
) -> StdResult<(), RpcError> {
    let key = command_id.0.to_string();
    let mut pending = load_pending_creates(store);
    pending.insert(key, PendingCreate::Chat(claim.clone()));
    save_pending_creates(store, &pending)
}

pub(super) fn claim_pending_terminal(
    store: &Store,
    command_id: CommandId,
) -> StdResult<(TerminalId, bool), RpcError> {
    let key = command_id.0.to_string();
    let mut pending = load_pending_creates(store);
    if let Some(PendingCreate::Terminal { terminal_id }) = pending.get(&key) {
        return Ok((terminal_id.clone(), true));
    }
    if pending.len() >= MAX_PENDING_CREATES
        && let Some(oldest) = pending.keys().next().cloned()
    {
        pending.remove(&oldest);
    }
    let terminal_id = TerminalId::new(format!("sheprd-{}", uuid::Uuid::new_v4().simple()))
        .map_err(internal_err)?;
    pending.insert(
        key,
        PendingCreate::Terminal {
            terminal_id: terminal_id.clone(),
        },
    );
    save_pending_creates(store, &pending)?;
    Ok((terminal_id, false))
}

pub(super) fn clear_pending_create(store: &Store, command_id: CommandId) {
    let key = command_id.0.to_string();
    let mut pending = load_pending_creates(store);
    if pending.remove(&key).is_some()
        && let Ok(encoded) = serde_json::to_string(&pending)
    {
        let _ = store.set_meta(META_PENDING_CREATES, &encoded);
    }
}

fn internal_err(error: impl std::fmt::Display) -> RpcError {
    RpcError::new(RpcErrorCode::Internal, error.to_string())
}
