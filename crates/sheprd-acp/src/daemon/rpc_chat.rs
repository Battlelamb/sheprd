//! Stream 0 RPC handlers for daemon-managed chat sessions.

use std::{result::Result as StdResult, sync::Arc};

use sheprd_chat_protocol::{Command as ChatCommand, OptionValue};
use sheprd_daemon::protocol::{
    Agent, ChatRecord, CommandId, EndpointId, EventKind, ReplyBody, RpcError, RpcErrorCode,
    RunState, ThreadId,
};

use super::{
    chat::{ChatWorkerHandle, SpawnChatSpec},
    pending::{claim_pending_chat, update_pending_chat},
    rpc::{internal_err, resolve_daemon_cwd},
    server::{SharedDaemon, now_unix_ms},
};

impl SharedDaemon {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn op_create_chat(
        &self,
        command_id: CommandId,
        workspace_id: Option<String>,
        cwd: String,
        agent: Agent,
        model: Option<String>,
        mode: Option<String>,
        auto_accept: bool,
        prompt: Option<String>,
        title: Option<String>,
        resume_session_id: Option<String>,
        continue_from: Option<String>,
        find_file: Option<String>,
    ) -> StdResult<ReplyBody, RpcError> {
        if cwd.trim().is_empty() {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "cwd must be non-empty",
            ));
        }
        let cwd = resolve_daemon_cwd(&cwd);
        if let Some(text) = prompt.as_deref() {
            if text.trim().is_empty() {
                return Err(RpcError::new(
                    RpcErrorCode::InvalidRequest,
                    "prompt must be non-empty when provided",
                ));
            }
            if text.len() > sheprd_chat_protocol::MAX_PROMPT_SIZE {
                return Err(RpcError::new(
                    RpcErrorCode::InvalidRequest,
                    "prompt exceeds maximum allowed size",
                ));
            }
        }
        let (mut claim, recovered_claim) = {
            let state = self.lock_state();
            claim_pending_chat(&state.store, command_id, &self.boot_id)?
        };
        let thread_id = claim.thread_id;
        let endpoint_id = claim.endpoint_id.clone();
        let _launch_guard = self.claim_chat_launch(thread_id);
        if recovered_claim {
            let existing = {
                let state = self.lock_state();
                state.store.get_chat(&thread_id).map_err(internal_err)?
            };
            if let Some(record) = existing {
                return Ok(ReplyBody::Chat(Box::new(record)));
            }
        }
        let spec = SpawnChatSpec {
            thread_id,
            endpoint_id: endpoint_id.clone(),
            cwd: cwd.clone(),
            agent,
            adapter: 0,
            resume_session_id: resume_session_id.clone(),
            continue_from,
            find_file,
            title: title.clone(),
        };
        let attached = if recovered_claim
            && let Ok(Some(live)) = self.chat_launcher.probe_and_attach(&endpoint_id)
        {
            live
        } else {
            let spawned = self
                .chat_launcher
                .spawn(&spec)
                .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
            claim.worker_pid = spawned.pid;
            claim.boot_id = Some(self.boot_id.clone());
            claim.auto_accept_acked = false;
            claim.mode_acked = false;
            claim.model_acked = false;
            claim.prompt_acked = false;
            {
                let state = self.lock_state();
                let _ = update_pending_chat(&state.store, command_id, &claim);
            }
            spawned
        };
        let claimed_same_boot_pid = (claim.boot_id.as_ref() == Some(&self.boot_id))
            .then_some(claim.worker_pid)
            .flatten();
        let pid = attached.pid.or(claimed_same_boot_pid);
        // Stop the unregistered detached worker if handshake or startup commands
        // fail before registration so failed creates never leak running agents.
        let mut abort_guard = StopChatOnAbort {
            daemon: self,
            pid,
            endpoint_id: endpoint_id.clone(),
            armed: true,
        };
        let attached = super::chat::AttachedChat {
            pid,
            connection: attached.connection,
        };
        let mut handshaken =
            ChatWorkerHandle::connect_and_snapshot(thread_id, attached, false, None)
                .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;

        // Deliver every requested startup command and await its worker Ack
        // before marking it completed in the durable claim so crash-retries
        // finish any missing command without losing settings or the initial task.
        if auto_accept && !claim.auto_accept_acked {
            handshaken
                .send_command_await_ack(ChatCommand::SetAutoAccept { on: true })
                .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
            claim.auto_accept_acked = true;
            let state = self.lock_state();
            let _ = update_pending_chat(&state.store, command_id, &claim);
        }
        if let Some(mode_id) = mode.as_deref()
            && !claim.mode_acked
        {
            handshaken
                .send_command_await_ack(ChatCommand::SetMode {
                    id: mode_id.to_owned(),
                })
                .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
            claim.mode_acked = true;
            let state = self.lock_state();
            let _ = update_pending_chat(&state.store, command_id, &claim);
        }
        if let Some(model_id) = model.as_deref()
            && !claim.model_acked
        {
            handshaken
                .send_command_await_ack(ChatCommand::SetOption {
                    id: "model".to_owned(),
                    value: OptionValue::Choice {
                        id: model_id.to_owned(),
                    },
                })
                .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
            claim.model_acked = true;
            let state = self.lock_state();
            let _ = update_pending_chat(&state.store, command_id, &claim);
        }
        let mut prompt_sent_now = false;
        if let Some(text) = prompt
            && !claim.prompt_acked
        {
            if !handshaken.initial_state.has_user_activity {
                let rejected = handshaken
                    .send_command_await_ack(ChatCommand::Prompt {
                        text,
                        attachments: Vec::new(),
                        origin: None,
                    })
                    .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
                if let Some(reason) = rejected {
                    handshaken.handle.detach_preserving_worker();
                    return Err(RpcError::new(
                        RpcErrorCode::Unavailable,
                        format!("chat worker rejected initial prompt: {reason:?}"),
                    ));
                }
                prompt_sent_now = true;
            }
            claim.prompt_acked = true;
            let state = self.lock_state();
            let _ = update_pending_chat(&state.store, command_id, &claim);
        }

        let mut record = ChatRecord {
            thread_id,
            endpoint_id,
            workspace_id,
            cwd,
            agent,
            adapter: 0,
            session_id: resume_session_id,
            title,
            run_state: RunState::Idle,
            blocked_reason: None,
            last_tool: None,
            auto_continue: true,
            auto_resume_turn_id: None,
            auto_resume_count: 0,
            queued_prompts: Vec::new(),
            last_boot_id: Some(self.boot_id.clone()),
            worker_pid: pid,
            archived: false,
            updated_at: now_unix_ms(),
        };
        // Apply the worker's initial Snapshot (plus any updates folded while
        // awaiting startup Acks) BEFORE registering and releasing live updates.
        // Only mark Working when we actually dispatched a new prompt just now;
        // if a recovered worker already finished its task and reported Idle,
        // preserve that Idle state.
        handshaken.initial_state.apply_to(&mut record);
        if prompt_sent_now && record.run_state == RunState::Idle {
            record.run_state = RunState::Working;
        }
        self.register_chat_worker(record.clone(), Arc::clone(&handshaken.handle));
        if let Err(error) = handshaken.observer.start(self.chat_events_tx.clone()) {
            {
                let mut state = self.lock_state();
                if state
                    .chats
                    .get(&thread_id)
                    .is_some_and(|h| h.connection_id == handshaken.handle.connection_id)
                {
                    state.chats.remove(&thread_id);
                }
                let _ = state.store.delete_chat(&thread_id);
                let event = state.events.publish(EventKind::ChatRemoved { thread_id });
                let _ = state.store.set_event_seq(event.seq);
            }
            handshaken.handle.detach_preserving_worker();
            return Err(RpcError::new(RpcErrorCode::Internal, error.to_string()));
        }
        abort_guard.armed = false;
        Ok(ReplyBody::Chat(Box::new(record)))
    }

    pub(super) fn op_wake_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
        // Coordinate per-chat launch ownership with startup revival so waking a
        // chat never races with an in-flight revival of the same ThreadId.
        let _launch_guard = self.claim_chat_launch(thread_id);
        let (record, already_live) = {
            let state = self.lock_state();
            let Some(record) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("chat `{thread_id}` not found"),
                ));
            };
            let live = state.chats.contains_key(&thread_id);
            (record, live)
        };
        if already_live {
            return Ok(ReplyBody::Chat(Box::new(record)));
        }
        // Probe the existing endpoint BEFORE spawning so waking an archived or
        // detached chat reattaches to its live worker and preserves the real PID.
        let (attached, spawned_fresh) =
            match self.chat_launcher.probe_and_attach(&record.endpoint_id) {
                Ok(Some(live)) => (live, false),
                Ok(None) | Err(_) => {
                    let spec = SpawnChatSpec {
                        thread_id: record.thread_id,
                        endpoint_id: record.endpoint_id.clone(),
                        cwd: record.cwd.clone(),
                        agent: record.agent,
                        adapter: record.adapter,
                        resume_session_id: record.session_id.clone(),
                        continue_from: None,
                        find_file: None,
                        title: record.title.clone(),
                    };
                    let spawned = self
                        .chat_launcher
                        .spawn(&spec)
                        .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
                    (spawned, true)
                }
            };

        let same_boot_pid = (record.last_boot_id.as_ref() == Some(&self.boot_id))
            .then_some(record.worker_pid)
            .flatten();
        let pid = attached.pid.or(same_boot_pid);
        let handshaken = ChatWorkerHandle::connect_and_snapshot(thread_id, attached, false, None)
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;

        // Re-check the current stored record under the state lock so a
        // concurrent `DeleteChat` can never be resurrected by a stale wake.
        let registered = {
            let mut state = self.lock_state();
            let Some(mut latest) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
                drop(state);
                handshaken.handle.detach_preserving_worker();
                if spawned_fresh {
                    self.chat_launcher.stop_worker(pid, &record.endpoint_id);
                }
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("chat `{thread_id}` not found"),
                ));
            };
            // Preserve undelivered pre-reboot prompts in durable recovery
            // storage before replacing `latest.queued_prompts` with the live
            // worker's queue so a daemon restart during network wait never
            // loses them and reboot recovery never replays live prompts.
            if latest.last_boot_id.as_ref() != Some(&self.boot_id)
                && !latest.queued_prompts.is_empty()
            {
                super::recovery_queue::stash(
                    &state.store,
                    latest.thread_id,
                    &latest.queued_prompts,
                );
            }
            handshaken.initial_state.apply_to(&mut latest);
            latest.worker_pid = pid;
            latest.archived = false;
            latest.last_boot_id = Some(self.boot_id.clone());
            latest.updated_at = now_unix_ms();
            let _ = state.store.upsert_chat(&latest);
            state
                .chats
                .insert(latest.thread_id, Arc::clone(&handshaken.handle));
            let ev = state
                .events
                .publish(EventKind::ChatUpserted(Box::new(latest.clone())));
            let _ = state.store.set_event_seq(ev.seq);
            latest
        };
        handshaken
            .observer
            .start(self.chat_events_tx.clone())
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;
        Ok(ReplyBody::Chat(Box::new(registered)))
    }

    pub(super) fn op_archive_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
        let _launch_guard = self.claim_chat_launch(thread_id);
        let handle = {
            let mut state = self.lock_state();
            let changed = state
                .store
                .set_chat_archived(&thread_id, true, now_unix_ms())
                .map_err(internal_err)?;
            if !changed {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("chat `{thread_id}` not found"),
                ));
            }
            let handle = state.chats.remove(&thread_id);
            let event = state.events.publish(EventKind::ChatRemoved { thread_id });
            let _ = state.store.set_event_seq(event.seq);
            handle
        };
        if let Some(handle) = handle {
            handle.detach_preserving_worker();
        }
        Ok(ReplyBody::Ok)
    }

    pub(super) fn op_delete_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
        let _launch_guard = self.claim_chat_launch(thread_id);
        let (record, handle) = {
            let mut state = self.lock_state();
            let Some(record) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("chat `{thread_id}` not found"),
                ));
            };
            let _ = state.store.delete_chat(&thread_id).map_err(internal_err)?;
            super::recovery_queue::clear(&state.store, &thread_id);
            let handle = state.chats.remove(&thread_id);
            let event = state.events.publish(EventKind::ChatRemoved { thread_id });
            let _ = state.store.set_event_seq(event.seq);
            (record, handle)
        };
        // Only signal a worker PID when we hold a live same-boot handle or can
        // confirm the chat's private socket is still listening on this boot, so
        // a stale pre-reboot or recycled PID can never target an unrelated process.
        let same_boot_pid = (record.last_boot_id.as_ref() == Some(&self.boot_id))
            .then_some(record.worker_pid)
            .flatten();
        if let Some(handle) = handle {
            handle.detach_preserving_worker();
            self.chat_launcher
                .stop_worker(handle.pid.or(same_boot_pid), &record.endpoint_id);
        } else if let Ok(Some(live)) = self.chat_launcher.probe_and_attach(&record.endpoint_id) {
            let live_pid = live.pid.or(same_boot_pid);
            drop(live);
            if live_pid.is_some() {
                self.chat_launcher
                    .stop_worker(live_pid, &record.endpoint_id);
            }
        }
        Ok(ReplyBody::Ok)
    }

    pub(super) fn op_set_chat_auto_continue(
        &self,
        thread_id: ThreadId,
        enabled: bool,
    ) -> StdResult<ReplyBody, RpcError> {
        let mut state = self.lock_state();
        let changed = state
            .store
            .set_chat_auto_continue(&thread_id, enabled, now_unix_ms())
            .map_err(internal_err)?;
        if !changed {
            return Err(RpcError::new(
                RpcErrorCode::NotFound,
                format!("chat `{thread_id}` not found"),
            ));
        }
        let Some(record) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
            return Err(RpcError::new(
                RpcErrorCode::NotFound,
                format!("chat `{thread_id}` not found"),
            ));
        };
        let event = state
            .events
            .publish(EventKind::ChatUpserted(Box::new(record.clone())));
        let _ = state.store.set_event_seq(event.seq);
        Ok(ReplyBody::Chat(Box::new(record)))
    }

    pub(super) fn op_rename_chat(
        &self,
        thread_id: ThreadId,
        title: Option<String>,
    ) -> StdResult<ReplyBody, RpcError> {
        let mut state = self.lock_state();
        let Some(mut record) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
            return Err(RpcError::new(
                RpcErrorCode::NotFound,
                format!("chat `{thread_id}` not found"),
            ));
        };
        record.title = title;
        record.updated_at = now_unix_ms();
        state.store.upsert_chat(&record).map_err(internal_err)?;
        let event = state
            .events
            .publish(EventKind::ChatUpserted(Box::new(record.clone())));
        let _ = state.store.set_event_seq(event.seq);
        Ok(ReplyBody::Chat(Box::new(record)))
    }
}

struct StopChatOnAbort<'a> {
    daemon: &'a SharedDaemon,
    pid: Option<u32>,
    endpoint_id: EndpointId,
    armed: bool,
}

impl Drop for StopChatOnAbort<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.daemon
                .chat_launcher
                .stop_worker(self.pid, &self.endpoint_id);
        }
    }
}
