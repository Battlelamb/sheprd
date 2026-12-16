//! Stream 0 RPC dispatch with strict idempotency via SQLite `command_receipts`.

use std::{collections::BTreeMap, result::Result as StdResult};

use sheprd_daemon::{
    protocol::{
        Agent, BootPolicy, ChatRecord, DaemonInfoSnapshot, Edit, EndpointId, EventKind, Op,
        REVISION as PROTOCOL_REVISION, Reply, ReplyBody, Request, RpcError, RpcErrorCode, RunState,
        ShutdownKind, StateSnapshot, TerminalId, TerminalRecord, ThreadId,
        VERSION as PROTOCOL_VERSION,
    },
    scrollback::{RingLog, sanitize_replay},
};

use super::{
    chat::{ChatWorkerHandle, SpawnChatSpec},
    pty::{HolderHandle, SpawnPtySpec},
    server::{SharedDaemon, now_unix_ms},
};

const DEFAULT_CAPTURE_BYTES: usize = 256 * 1024;

impl SharedDaemon {
    /// Dispatches one Stream 0 RPC request with strict idempotency via
    /// `Store::command_receipts` for every mutating operation.
    pub(crate) fn handle_request(&self, request: Request) -> Reply {
        let mutating = is_mutating(&request.op);
        if mutating {
            let cached = {
                let state = self.lock_state();
                state.store.get_receipt(&request.id).ok().flatten()
            };
            if let Some(reply) = cached {
                return reply;
            }
        }

        let (result, trigger_upgrade_drain) = self.execute_op(&request.op);
        let seq = {
            let state = self.lock_state();
            state.events.current_seq()
        };
        let reply = Reply {
            id: request.id,
            seq,
            result,
        };

        if mutating {
            let mut state = self.lock_state();
            let _ = state.store.record_receipt(&reply, now_unix_ms());
        }

        if trigger_upgrade_drain {
            self.request_shutdown(ShutdownKind::Upgrade);
        }

        reply
    }

    fn execute_op(&self, op: &Op) -> (StdResult<ReplyBody, RpcError>, bool) {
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
                labels,
            } => (
                self.op_spawn_terminal(
                    workspace_id.clone(),
                    cwd.clone(),
                    argv.clone(),
                    env.clone(),
                    *cols,
                    *rows,
                    *boot_policy,
                    label.clone(),
                    labels.clone(),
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
                resume_session_id,
                continue_from,
            } => (
                self.op_create_chat(
                    workspace_id.clone(),
                    cwd.clone(),
                    *agent,
                    model.clone(),
                    mode.clone(),
                    *auto_accept,
                    prompt.clone(),
                    title.clone(),
                    resume_session_id.clone(),
                    continue_from.clone(),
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
        workspace_id: Option<String>,
        cwd: String,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
        boot_policy: BootPolicy,
        label: Option<String>,
        labels: BTreeMap<String, String>,
    ) -> StdResult<ReplyBody, RpcError> {
        if cwd.trim().is_empty() || cols == 0 || rows == 0 {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "cwd must be non-empty and cols/rows must be > 0",
            ));
        }
        let terminal_id = TerminalId::new(format!("sheprd-{}", uuid::Uuid::new_v4().simple()))
            .map_err(internal_err)?;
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
            socket_path,
            scrollback_dir,
            boot_id: self.boot_id.clone(),
            cwd: cwd.clone(),
            argv: argv.clone(),
            env: env.clone(),
            cols,
            rows,
            restore_banner: None,
        };
        let attached = self
            .pty_launcher
            .spawn(&spec)
            .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
        let holder_pid = attached.hello.pid;
        let handle = HolderHandle::attach(attached, self.holder_events_tx.clone())
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;

        let record = TerminalRecord {
            id: terminal_id,
            workspace_id,
            label,
            labels,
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
        self.register_holder(record.clone(), handle);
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
    ) -> StdResult<ReplyBody, RpcError> {
        if cwd.trim().is_empty() {
            return Err(RpcError::new(
                RpcErrorCode::InvalidRequest,
                "cwd must be non-empty",
            ));
        }
        let thread_id = ThreadId::random();
        let endpoint_id = EndpointId::random();
        let spec = SpawnChatSpec {
            thread_id,
            endpoint_id: endpoint_id.clone(),
            cwd: cwd.clone(),
            agent,
            adapter: 0,
            resume_session_id: resume_session_id.clone(),
            continue_from,
            title: title.clone(),
        };
        let attached = self
            .chat_launcher
            .spawn(&spec)
            .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
        let pid = attached.pid;
        let handle = ChatWorkerHandle::attach(thread_id, attached, self.chat_events_tx.clone())
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;
        handle.apply_initial_settings(auto_accept, mode.as_deref(), model.as_deref());
        let run_state = if let Some(text) = prompt {
            let _ = handle.send_prompt(text);
            RunState::Working
        } else {
            RunState::Idle
        };

        let record = ChatRecord {
            thread_id,
            endpoint_id,
            workspace_id,
            cwd,
            agent,
            adapter: 0,
            session_id: resume_session_id,
            title,
            run_state,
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
        self.register_chat_worker(record.clone(), handle);
        Ok(ReplyBody::Chat(Box::new(record)))
    }

    fn op_wake_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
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
        let spec = SpawnChatSpec {
            thread_id: record.thread_id,
            endpoint_id: record.endpoint_id.clone(),
            cwd: record.cwd.clone(),
            agent: record.agent,
            adapter: record.adapter,
            resume_session_id: record.session_id.clone(),
            continue_from: None,
            title: record.title.clone(),
        };
        let attached = self
            .chat_launcher
            .spawn(&spec)
            .map_err(|e| RpcError::new(RpcErrorCode::Unavailable, e.to_string()))?;
        let pid = attached.pid;
        let handle = ChatWorkerHandle::attach(thread_id, attached, self.chat_events_tx.clone())
            .map_err(|e| RpcError::new(RpcErrorCode::Internal, e.to_string()))?;
        let mut updated = record;
        updated.worker_pid = pid;
        updated.archived = false;
        updated.run_state = RunState::Idle;
        updated.last_boot_id = Some(self.boot_id.clone());
        updated.updated_at = now_unix_ms();
        self.register_chat_worker(updated.clone(), handle);
        Ok(ReplyBody::Chat(Box::new(updated)))
    }

    fn op_archive_chat(&self, thread_id: ThreadId) -> StdResult<ReplyBody, RpcError> {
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
        let (record, handle) = {
            let mut state = self.lock_state();
            let Some(record) = state.store.get_chat(&thread_id).map_err(internal_err)? else {
                return Err(RpcError::new(
                    RpcErrorCode::NotFound,
                    format!("chat `{thread_id}` not found"),
                ));
            };
            let _ = state.store.delete_chat(&thread_id).map_err(internal_err)?;
            let handle = state.chats.remove(&thread_id);
            let event = state.events.publish(EventKind::ChatRemoved { thread_id });
            let _ = state.store.set_event_seq(event.seq);
            (record, handle)
        };
        if let Some(handle) = handle {
            handle.detach_preserving_worker();
            self.chat_launcher
                .stop_worker(handle.pid.or(record.worker_pid), &record.endpoint_id);
        } else {
            self.chat_launcher
                .stop_worker(record.worker_pid, &record.endpoint_id);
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

fn is_mutating(op: &Op) -> bool {
    !matches!(
        op,
        Op::Ping | Op::Info | Op::ListState | Op::CaptureTerminal { .. }
    )
}

fn internal_err(error: impl std::fmt::Display) -> RpcError {
    RpcError::new(RpcErrorCode::Internal, error.to_string())
}
