//! Stream 0 RPC dispatch with strict idempotency via SQLite `command_receipts`
//! and in-flight command deduplication across concurrent retries.

use std::{result::Result as StdResult, sync::Arc};

use sheprd_chat_protocol::{Command as ChatCommand, OptionValue};
use sheprd_daemon::{
    protocol::{
        Agent, BootPolicy, ChatRecord, CommandId, DaemonInfoSnapshot, Edit, EventKind, Op,
        REVISION as PROTOCOL_REVISION, Reply, ReplyBody, Request, RpcError, RpcErrorCode, RunState,
        ShutdownKind, StateSnapshot, TerminalId, TerminalRecord, ThreadId,
        VERSION as PROTOCOL_VERSION,
    },
    scrollback::{RingLog, sanitize_replay},
};

use super::{
    chat::{ChatWorkerHandle, SpawnChatSpec},
    pending::{
        claim_pending_chat, claim_pending_terminal, clear_pending_create, update_pending_chat,
    },
    pty::{HolderHandle, SpawnPtySpec},
    server::{InFlightReply, SharedDaemon, now_unix_ms},
};

const DEFAULT_CAPTURE_BYTES: usize = 256 * 1024;

/// Ensures an in-flight command claim is always released and waiters notified,
/// even if execution exits unexpectedly.
struct InFlightGuard<'a> {
    daemon: &'a SharedDaemon,
    id: CommandId,
    slot: Arc<InFlightReply>,
    completed: bool,
}

impl<'a> InFlightGuard<'a> {
    fn complete(mut self, reply: Reply) -> Reply {
        {
            let mut state = self.daemon.lock_state();
            let _ = state.store.record_receipt(&reply, now_unix_ms());
            clear_pending_create(&state.store, self.id);
            state.in_flight.remove(&self.id);
        }
        self.slot.finish(Some(reply.clone()));
        self.completed = true;
        reply
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut state = self.daemon.lock_state();
            state.in_flight.remove(&self.id);
            drop(state);
            self.slot.finish(None);
        }
    }
}

impl SharedDaemon {
    /// Dispatches one Stream 0 RPC request with strict idempotency via
    /// `Store::command_receipts` and in-flight claim deduplication for every
    /// mutating operation.
    pub(crate) fn handle_request(&self, request: Request) -> Reply {
        let mutating = is_mutating(&request.op);
        let guard = if mutating {
            loop {
                let claim = {
                    let mut state = self.lock_state();
                    if let Some(reply) = state.store.get_receipt(&request.id).ok().flatten() {
                        return reply;
                    }
                    if let Some(existing) = state.in_flight.get(&request.id).cloned() {
                        Err(existing)
                    } else {
                        let slot = Arc::new(InFlightReply::new());
                        state.in_flight.insert(request.id, Arc::clone(&slot));
                        Ok(slot)
                    }
                };
                match claim {
                    Ok(slot) => {
                        break Some(InFlightGuard {
                            daemon: self,
                            id: request.id,
                            slot,
                            completed: false,
                        });
                    }
                    Err(waiter) => {
                        if let Some(reply) = waiter.wait() {
                            return reply;
                        }
                        // Previous claimant exited without completing; loop to re-check.
                    }
                }
            }
        } else {
            None
        };

        let (result, trigger_upgrade_drain) = self.execute_op(request.id, &request.op);
        let seq = {
            let state = self.lock_state();
            state.events.current_seq()
        };
        let reply = Reply {
            id: request.id,
            seq,
            result,
        };

        let reply = match guard {
            Some(guard) => guard.complete(reply),
            None => reply,
        };

        if trigger_upgrade_drain {
            self.request_shutdown(ShutdownKind::Upgrade);
        }

        reply
    }

    fn execute_op(&self, command_id: CommandId, op: &Op) -> (StdResult<ReplyBody, RpcError>, bool) {
        match op {
            Op::Ping => (Ok(ReplyBody::Pong), false),
            Op::Info => (self.op_info(), false),
            Op::ListState => (self.op_list_state(), false),
            Op::EditSpaces { edits } => (self.op_edit_spaces(edits.clone()), false),
            Op::SpawnTerminal {
                workspace_id,
                cwd,
                argv,
                env,
                cols,
                rows,
                boot_policy,
                label,
            } => (
                self.op_spawn_terminal(
                    command_id,
                    workspace_id.clone(),
                    cwd.clone(),
                    argv.clone(),
                    env.clone(),
                    *cols,
                    *rows,
                    *boot_policy,
                    label.clone(),
                ),
                false,
            ),
            Op::KillTerminal { id } => (self.op_kill_terminal(id), false),
            Op::ResizeTerminal { id, cols, rows } => {
                (self.op_resize_terminal(id, *cols, *rows), false)
            }
            Op::UpdateTerminalMeta {
                id,
                boot_policy,
                label,
            } => (
                self.op_update_terminal_meta(id, *boot_policy, label.clone()),
                false,
            ),
            Op::CaptureTerminal { id, max_bytes } => {
                (self.op_capture_terminal(id, *max_bytes), false)
            }
            Op::SendTerminalInput { id, bytes } => {
                (self.op_send_terminal_input(id, bytes.clone()), false)
            }
            Op::CreateChat {
                workspace_id,
                cwd,
                agent,
                model,
                mode,
                auto_accept,
                prompt,
                title,
            } => (
                self.op_create_chat(
                    command_id,
                    workspace_id.clone(),
                    cwd.clone(),
                    *agent,
                    model.clone(),
                    mode.clone(),
                    *auto_accept,
                    prompt.clone(),
                    title.clone(),
                ),
                false,
            ),
            Op::WakeChat { thread_id } => (self.op_wake_chat(*thread_id), false),
            Op::ArchiveChat { thread_id } => (self.op_archive_chat(*thread_id), false),
            Op::DeleteChat { thread_id } => (self.op_delete_chat(*thread_id), false),
            Op::SetChatAutoContinue { thread_id, enabled } => {
                (self.op_set_chat_auto_continue(*thread_id, *enabled), false)
            }
            Op::DrainAndReload => (Ok(ReplyBody::Ok), true),
        }
    }

    fn op_info(&self) -> StdResult<ReplyBody, RpcError> {
        let state = self.lock_state();
        let terminal_count = state
            .store
            .list_terminals(false)
            .map(|v| v.len())
            .map_err(internal_err)?;
        let chat_count = state
            .store
            .list_chats(false)
            .map(|v| v.len())
            .map_err(internal_err)?;
        let (last_shutdown_kind, last_shutdown_at) = match state.last_shutdown {
            Some((kind, at)) => (Some(kind), Some(at)),
            None => (None, None),
        };
        let uptime_ms = u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
        Ok(ReplyBody::Info(Box::new(DaemonInfoSnapshot {
            boot_id: self.boot_id.clone(),
            chat_count,
            last_shutdown_at,
            last_shutdown_kind,
            pid: std::process::id(),
            protocol_revision: PROTOCOL_REVISION,
            protocol_version: PROTOCOL_VERSION,
            revival: state.revival,
            terminal_count,
            uptime_ms,
            version: env!("CARGO_PKG_VERSION").to_owned(),
        })))
    }

    fn op_list_state(&self) -> StdResult<ReplyBody, RpcError> {
        let state = self.lock_state();
        let (spaces_version, spaces) = state.store.load_spaces().map_err(internal_err)?;
        let terminals = state.store.list_terminals(false).map_err(internal_err)?;
        let chats = state.store.list_chats(false).map_err(internal_err)?;
        let seq = state.events.current_seq();
        Ok(ReplyBody::State(Box::new(StateSnapshot {
            seq,
            boot_id: self.boot_id.clone(),
            spaces_version,
            spaces,
            terminals,
            chats,
        })))
    }

    fn op_edit_spaces(&self, edits: Vec<Edit>) -> StdResult<ReplyBody, RpcError> {
        let mut state = self.lock_state();
        let (version, spaces) =
            state
                .store
                .apply_spaces_edits(edits)
                .map_err(|error| match error {
                    sheprd_daemon::Error::Spaces(err) => {
                        RpcError::new(RpcErrorCode::SpacesRejected, err.to_string())
                    }
                    other => internal_err(other),
                })?;
        let event = state.events.publish(EventKind::SpacesUpdated {
            version,
            spaces: Box::new(spaces.clone()),
        });
        let _ = state.store.set_event_seq(event.seq);
        Ok(ReplyBody::Spaces {
            version,
            spaces: Box::new(spaces),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn op_spawn_terminal(
        &self,
        command_id: CommandId,
        workspace_id: Option<String>,
        cwd: String,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
        boot_policy: BootPolicy,
        label: Option<String>,
    ) -> StdResult<ReplyBody, RpcError> {
        if cwd.trim().is_empty() || cols == 0 || rows == 0 {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "cwd must be non-empty and cols/rows must be > 0",
            ));
        }
        let cwd = resolve_daemon_cwd(&cwd);
        let (terminal_id, recovered_claim, existing) = {
            let state = self.lock_state();
            let (id, recovered) = claim_pending_terminal(&state.store, command_id)?;
            let existing = if recovered {
                state.store.get_terminal(&id).map_err(internal_err)?
            } else {
                None
            };
            (id, recovered, existing)
        };
        if let Some(record) = existing {
            return Ok(ReplyBody::Terminal(Box::new(record)));
        }
        let socket_path = self
            .paths
            .pty_socket_path(&terminal_id)
            .map_err(internal_err)?;
        let scrollback_dir = self
            .paths
            .scrollback_dir(&terminal_id)
            .map_err(internal_err)?;
        let spec = SpawnPtySpec {
            terminal_id: terminal_id.clone(),
            socket_path: socket_path.clone(),
            scrollback_dir,
            boot_id: self.boot_id.clone(),
            cwd: cwd.clone(),
            argv: argv.clone(),
            env: env.clone(),
            cols,
            rows,
            restore_banner: None,
        };
        let attached = if recovered_claim
            && let Ok(Some(live)) = self.pty_launcher.probe_and_attach(&socket_path)
        {
            live
        } else {
            self.pty_launcher
                .spawn(&spec)
                .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?
        };
        let holder_pid = attached.hello.pid;
        let (handle, observer) = HolderHandle::prepare(attached)
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;

        let record = TerminalRecord {
            id: terminal_id,
            workspace_id,
            label,
            cwd,
            argv,
            env,
            cols,
            rows,
            title: None,
            osc7577: None,
            boot_policy,
            run_state: RunState::Running,
            last_boot_id: Some(self.boot_id.clone()),
            holder_pid: Some(holder_pid),
            exit_code: None,
            updated_at: now_unix_ms(),
            closed: false,
        };
        self.register_holder(record.clone(), Arc::clone(&handle));
        if let Err(error) = observer.start(self.holder_events_tx.clone()) {
            let mut state = self.lock_state();
            if state
                .holders
                .get(&record.id)
                .is_some_and(|current| current.connection_id == handle.connection_id)
            {
                state.holders.remove(&record.id);
            }
            drop(state);
            handle.kill();
            return Err(RpcError::new(RpcErrorCode::Internal, error.to_string()));
        }
        Ok(ReplyBody::Terminal(Box::new(record)))
    }

    fn op_kill_terminal(&self, id: &TerminalId) -> StdResult<ReplyBody, RpcError> {
        let holder = {
            let mut state = self.lock_state();
            let exists = state
                .store
                .mark_terminal_closed(id, None, now_unix_ms())
                .map_err(internal_err)?;
            if !exists {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("terminal `{}` not found", id.as_str()),
                ));
            }
            let holder = state.holders.remove(id);
            let event = state
                .events
                .publish(EventKind::TerminalRemoved { id: id.clone() });
            let _ = state.store.set_event_seq(event.seq);
            holder
        };
        if let Some(holder) = holder {
            holder.kill();
        } else if let Ok(socket_path) = self.paths.pty_socket_path(id)
            && let Ok(Some(live)) = self.pty_launcher.probe_and_attach(&socket_path)
        {
            // Fallback for a live holder whose daemon supervision socket was
            // transiently dropped (e.g. after an input queue overflow): probe
            // and shut it down directly so `kill` never leaves an orphan shell.
            live.shutdown_and_close();
        }
        Ok(ReplyBody::Ok)
    }

    fn op_resize_terminal(
        &self,
        id: &TerminalId,
        cols: u16,
        rows: u16,
    ) -> StdResult<ReplyBody, RpcError> {
        if cols == 0 || rows == 0 {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "cols and rows must be > 0",
            ));
        }
        let (record, holder) = {
            let mut state = self.lock_state();
            let Some(mut record) = state.store.get_terminal(id).map_err(internal_err)? else {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("terminal `{}` not found", id.as_str()),
                ));
            };
            record.cols = cols;
            record.rows = rows;
            record.updated_at = now_unix_ms();
            state.store.upsert_terminal(&record).map_err(internal_err)?;
            let event = state
                .events
                .publish(EventKind::TerminalUpserted(Box::new(record.clone())));
            let _ = state.store.set_event_seq(event.seq);
            let holder = state.holders.get(id).cloned();
            (record, holder)
        };
        if let Some(holder) = holder {
            let _ = holder.resize(cols, rows);
        }
        Ok(ReplyBody::Terminal(Box::new(record)))
    }

    fn op_update_terminal_meta(
        &self,
        id: &TerminalId,
        boot_policy: Option<BootPolicy>,
        label: Option<Option<String>>,
    ) -> StdResult<ReplyBody, RpcError> {
        let mut state = self.lock_state();
        let Some(mut record) = state.store.get_terminal(id).map_err(internal_err)? else {
            return Err(RpcError::new(
                RpcErrorCode::NotFound,
                format!("terminal `{}` not found", id.as_str()),
            ));
        };
        if let Some(policy) = boot_policy {
            record.boot_policy = policy;
        }
        if let Some(label) = label {
            record.label = label;
        }
        record.updated_at = now_unix_ms();
        state.store.upsert_terminal(&record).map_err(internal_err)?;
        let event = state
            .events
            .publish(EventKind::TerminalUpserted(Box::new(record.clone())));
        let _ = state.store.set_event_seq(event.seq);
        Ok(ReplyBody::Terminal(Box::new(record)))
    }

    fn op_capture_terminal(
        &self,
        id: &TerminalId,
        max_bytes: Option<usize>,
    ) -> StdResult<ReplyBody, RpcError> {
        let limit = max_bytes.unwrap_or(DEFAULT_CAPTURE_BYTES);
        let holder = {
            let state = self.lock_state();
            if state
                .store
                .get_terminal(id)
                .map_err(internal_err)?
                .is_none()
            {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("terminal `{}` not found", id.as_str()),
                ));
            }
            state.holders.get(id).cloned()
        };

        if let Some(holder) = holder
            && let Ok(bytes) = holder.read_scrollback(limit)
        {
            return Ok(ReplyBody::Capture { bytes });
        }

        // Fall back to the on-disk rotating scrollback ring-log when detached/exited.
        let dir = self.paths.scrollback_dir(id).map_err(internal_err)?;
        let bytes = if dir.exists() {
            let ring = RingLog::open(&dir).map_err(internal_err)?;
            let raw = ring.read_tail(limit).map_err(internal_err)?;
            sanitize_replay(&raw)
        } else {
            Vec::new()
        };
        Ok(ReplyBody::Capture { bytes })
    }

    fn op_send_terminal_input(
        &self,
        id: &TerminalId,
        bytes: Vec<u8>,
    ) -> StdResult<ReplyBody, RpcError> {
        let holder = {
            let state = self.lock_state();
            if state
                .store
                .get_terminal(id)
                .map_err(internal_err)?
                .is_none()
            {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("terminal `{}` not found", id.as_str()),
                ));
            }
            state.holders.get(id).cloned()
        };
        let Some(holder) = holder else {
            return Err(RpcError::new(
                RpcErrorCode::Unavailable,
                format!("terminal `{}` holder is not connected", id.as_str()),
            ));
        };
        holder
            .send_input(bytes)
            .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
        Ok(ReplyBody::Ok)
    }

    #[allow(clippy::too_many_arguments)]
    fn op_create_chat(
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
            resume_session_id: None,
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
            session_id: None,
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

    fn op_wake_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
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

    fn op_archive_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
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

    fn op_delete_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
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

    fn op_set_chat_auto_continue(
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
}

fn resolve_daemon_cwd(cwd: &str) -> String {
    if cwd == "~" {
        return std::env::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_owned());
    }
    cwd.to_owned()
}

struct StopChatOnAbort<'a> {
    daemon: &'a SharedDaemon,
    pid: Option<u32>,
    endpoint_id: sheprd_daemon::protocol::EndpointId,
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
fn is_mutating(op: &Op) -> bool {
    !matches!(
        op,
        Op::Ping | Op::Info | Op::ListState | Op::CaptureTerminal { .. }
    )
}

fn internal_err(error: impl std::fmt::Display) -> RpcError {
    RpcError::new(RpcErrorCode::Internal, error.to_string())
}
