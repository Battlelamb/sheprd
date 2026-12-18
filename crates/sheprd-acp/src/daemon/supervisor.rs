//! Supervisor event loop applying detached PTY holder and chat worker updates
//! to SQLite and the Stream 0 [`EventBus`], ignoring stale connection events.

use std::{
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};

use crossbeam_channel::Receiver;
use sheprd_daemon::{
    holder_protocol::{AgentStatus, PromptMark, ResumeReport},
    protocol::{EventKind, RunState},
};

use super::{
    Result,
    chat::ChatEvent,
    pty::{HolderEvent, HolderHandle},
    recovery_queue,
    server::{SharedDaemon, now_unix_ms},
};

/// Spawns the supervisor thread processing holder and chat worker events.
pub(crate) fn spawn_supervisor(
    daemon: Arc<SharedDaemon>,
    holder_rx: Receiver<HolderEvent>,
    chat_rx: Receiver<ChatEvent>,
) -> Result<JoinHandle<()>> {
    Ok(thread::Builder::new()
        .name("daemon-supervisor".to_owned())
        .spawn(move || {
            let tick = crossbeam_channel::tick(Duration::from_millis(50));
            loop {
                if daemon.is_shutting_down() {
                    break;
                }
                crossbeam_channel::select! {
                    recv(holder_rx) -> msg => match msg {
                        Ok(event) => handle_holder_event(&daemon, event),
                        Err(_) => break,
                    },
                    recv(chat_rx) -> msg => match msg {
                        Ok(event) => handle_chat_event(&daemon, event),
                        Err(_) => break,
                    },
                    recv(tick) -> _ => {}
                }
            }
        })?)
}

fn handle_holder_event(daemon: &SharedDaemon, event: HolderEvent) {
    let mut state = daemon.lock_state();
    match event {
        HolderEvent::Meta {
            id,
            connection_id,
            meta,
        } => {
            if !state
                .holders
                .get(&id)
                .is_some_and(|h| h.connection_id == connection_id)
            {
                return;
            }
            if let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
            {
                if let Some(cwd) = meta.cwd {
                    record.cwd = cwd;
                }
                if let Some(title) = meta.title {
                    record.title = Some(title);
                }
                if let Some(report) = meta.osc7577 {
                    record.osc7577 = match report {
                        ResumeReport::Set(cmd) => Some(cmd),
                        ResumeReport::Clear { .. } => None,
                    };
                }
                let entry = state.live_meta.entry(id.clone()).or_default();
                if let Some(fg) = meta.fg_process {
                    entry.0 = Some(fg);
                }
                if let Some(status) = meta.program_status {
                    if status.reporter.is_some() {
                        entry.1 = status.reporter;
                    }
                    record.run_state = match status.state {
                        AgentStatus::Working => RunState::Working,
                        AgentStatus::Blocked => RunState::Blocked,
                        AgentStatus::Idle | AgentStatus::Done => RunState::Idle,
                        AgentStatus::Unknown => {
                            entry.1 = None;
                            RunState::Running
                        }
                    };
                } else if matches!(meta.osc133, Some(PromptMark::PromptStart)) {
                    entry.1 = None;
                    if matches!(
                        record.run_state,
                        RunState::Working | RunState::Blocked | RunState::Idle
                    ) {
                        record.run_state = RunState::Running;
                    }
                }
                record.foreground = entry.0.clone();
                record.reporter = entry.1.clone();
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
        HolderEvent::Exited {
            id,
            connection_id,
            code,
            signal,
        } => {
            if !state
                .holders
                .get(&id)
                .is_some_and(|h| h.connection_id == connection_id)
            {
                return;
            }
            state.holders.remove(&id);
            state.live_meta.remove(&id);
            if let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
            {
                record.run_state = RunState::Exited;
                record.exit_code = code.or_else(|| signal.map(|s| 128 + s));
                record.holder_pid = None;
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
        HolderEvent::Disconnected {
            id,
            connection_id,
            clean_detach,
        } => {
            if !state
                .holders
                .get(&id)
                .is_some_and(|h| h.connection_id == connection_id)
            {
                return;
            }
            state.holders.remove(&id);
            state.live_meta.remove(&id);
            let should_probe = !clean_detach
                && !daemon.is_shutting_down()
                && state
                    .store
                    .get_terminal(&id)
                    .ok()
                    .flatten()
                    .is_some_and(|record| {
                        !record.closed
                            && matches!(
                                record.run_state,
                                RunState::Running
                                    | RunState::Working
                                    | RunState::Blocked
                                    | RunState::Idle
                                    | RunState::Resuming
                            )
                    });
            drop(state);

            if !should_probe {
                return;
            }

            // Re-probe the holder socket before marking the shell crashed: a
            // live holder can disconnect an individual client (e.g. on input
            // queue overflow) while the shell itself continues running.
            let reattached = daemon
                .paths
                .pty_socket_path(&id)
                .ok()
                .and_then(|socket_path| daemon.pty_launcher.probe_and_attach(&socket_path).ok())
                .flatten()
                .and_then(|attached| {
                    let pid = attached.hello.pid;
                    HolderHandle::prepare(attached)
                        .ok()
                        .map(|(handle, observer)| (pid, handle, observer))
                });

            if let Some((pid, handle, observer)) = reattached {
                let mut state = daemon.lock_state();
                match state.store.get_terminal(&id) {
                    Ok(Some(mut record)) if !record.closed && !state.holders.contains_key(&id) => {
                        state.holders.insert(id, handle);
                        if record.holder_pid != Some(pid) {
                            record.holder_pid = Some(pid);
                            record.updated_at = now_unix_ms();
                            let _ = state.store.upsert_terminal(&record);
                            let ev = state
                                .events
                                .publish(EventKind::TerminalUpserted(Box::new(record)));
                            let _ = state.store.set_event_seq(ev.seq);
                        }
                        drop(state);
                        let _ = observer.start(daemon.holder_events_tx.clone());
                    }
                    Ok(Some(record)) if record.closed => {
                        drop(state);
                        handle.kill();
                    }
                    _ => {
                        drop(state);
                        handle.detach_preserving_shell();
                    }
                }
                return;
            }

            let mut state = daemon.lock_state();
            if !daemon.is_shutting_down()
                && !state.holders.contains_key(&id)
                && let Ok(Some(mut record)) = state.store.get_terminal(&id)
                && !record.closed
                && matches!(
                    record.run_state,
                    RunState::Running
                        | RunState::Working
                        | RunState::Blocked
                        | RunState::Idle
                        | RunState::Resuming
                )
            {
                record.run_state = RunState::Crashed;
                record.holder_pid = None;
                record.foreground = None;
                record.reporter = None;
                record.updated_at = now_unix_ms();
                let _ = state.store.upsert_terminal(&record);
                let ev = state
                    .events
                    .publish(EventKind::TerminalUpserted(Box::new(record)));
                let _ = state.store.set_event_seq(ev.seq);
            }
        }
    }
}

fn handle_chat_event(daemon: &Arc<SharedDaemon>, event: ChatEvent) {
    let mut deferred_flush = None;
    {
        let mut state = daemon.lock_state();
        match event {
            ChatEvent::State {
                connection_id,
                update,
            } => {
                let Some(live_handle) = state
                    .chats
                    .get(&update.thread_id)
                    .filter(|h| h.connection_id == connection_id)
                    .cloned()
                else {
                    return;
                };
                if let Some(turn_id) = &update.new_user_turn_id {
                    let _ = state.store.reset_auto_resume_for_new_turn(
                        &update.thread_id,
                        Some(turn_id),
                        now_unix_ms(),
                    );
                }
                if let Ok(Some(mut record)) = state.store.get_chat(&update.thread_id)
                    && !record.archived
                {
                    let prev_queued_len = record.queued_prompts.len();
                    update.apply_to(&mut record);
                    record.updated_at = now_unix_ms();
                    let space_opened = record.run_state == RunState::Idle
                        || record.queued_prompts.len() < prev_queued_len;
                    let can_flush = space_opened
                        && daemon.auto_continue_on_reboot
                        && record.auto_continue
                        && record.run_state != RunState::Blocked
                        && recovery_queue::has_claimed(&state.store, &record.thread_id);
                    let _ = state.store.upsert_chat(&record);
                    let ev = state
                        .events
                        .publish(EventKind::ChatUpserted(Box::new(record)));
                    let _ = state.store.set_event_seq(ev.seq);
                    if can_flush {
                        deferred_flush = Some((update.thread_id, live_handle));
                    }
                }
            }
            ChatEvent::Disconnected {
                thread_id,
                connection_id,
                clean_detach,
            } => {
                // Ignore stale disconnects from observers already replaced by a newer
                // connection (e.g., ArchiveChat followed immediately by WakeChat).
                if !state
                    .chats
                    .get(&thread_id)
                    .is_some_and(|h| h.connection_id == connection_id)
                {
                    return;
                }
                state.chats.remove(&thread_id);
                if !clean_detach
                    && !daemon.is_shutting_down()
                    && let Ok(Some(mut record)) = state.store.get_chat(&thread_id)
                    && !record.archived
                {
                    record.worker_pid = None;
                    if matches!(record.run_state, RunState::Working | RunState::Resuming) {
                        record.run_state = RunState::Crashed;
                    }
                    record.updated_at = now_unix_ms();
                    let _ = state.store.upsert_chat(&record);
                    let ev = state
                        .events
                        .publish(EventKind::ChatUpserted(Box::new(record)));
                    let _ = state.store.set_event_seq(ev.seq);
                }
            }
        }
    }
    if let Some((thread_id, live_handle)) = deferred_flush {
        recovery_queue::spawn_deferred_flush(Arc::clone(daemon), thread_id, live_handle);
    }
}
