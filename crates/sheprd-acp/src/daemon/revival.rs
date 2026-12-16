//! Eager boot revival, same-boot zero-disruption reattachment, network
//! readiness gating, and automatic "keep going" continuation with safety rails.

mod terminals;

use std::{
    net::ToSocketAddrs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crossbeam_channel::Sender;
use sheprd_daemon::{
    boot::BootId,
    protocol::{ChatRecord, EndpointId, EventKind, RevivalStatus, RunState, ShutdownKind},
};

#[allow(unused_imports)]
pub(crate) use terminals::select_reboot_terminal_spec;
use terminals::{reattach_same_boot_terminals, revive_reboot_terminals};

use super::{
    chat::{
        ChatEvent, ChatWorkerHandle, REBOOT_CONTINUE_MARKER, SESSION_OPEN_TIMEOUT,
        SessionOpenOutcome, SpawnChatSpec, build_handoff_fallback,
    },
    pty::HolderEvent,
    recovery_queue,
    server::{SharedDaemon, ShutdownSignal, now_unix_ms},
};

/// Maximum number of concurrent PTY holder spawns during post-reboot revival.
pub(crate) const MAX_CONCURRENT_BOOT_SPAWNS: usize = 6;

/// Default maximum time to wait for outbound network readiness after a reboot.
pub(crate) const DEFAULT_NETWORK_WAIT: Duration = Duration::from_secs(60);

/// Default initial backoff between network readiness probes.
pub(crate) const DEFAULT_NETWORK_INITIAL_BACKOFF: Duration = Duration::from_millis(250);

/// Default maximum backoff between network readiness probes.
pub(crate) const DEFAULT_NETWORK_MAX_BACKOFF: Duration = Duration::from_secs(5);

/// Notice attached to `Blocked` chats interrupted by a reboot (never auto-continued).
pub(crate) const INTERRUPTED_APPROVAL_NOTICE: &str =
    "Interrupted while waiting for your approval before reboot";

/// Injectable network readiness predicate (tests replace this deterministically).
pub(crate) type NetworkProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// Tunable revival settings (production uses defaults; tests inject fast timers/probes).
#[derive(Clone)]
pub(crate) struct RevivalConfig {
    pub auto_continue_on_reboot: bool,
    pub max_concurrent_spawns: usize,
    pub network_max_wait: Duration,
    pub network_initial_backoff: Duration,
    pub network_max_backoff: Duration,
    pub network_probe: NetworkProbe,
    pub threads_dir: Option<PathBuf>,
}

impl Default for RevivalConfig {
    fn default() -> Self {
        Self {
            auto_continue_on_reboot: true,
            max_concurrent_spawns: MAX_CONCURRENT_BOOT_SPAWNS,
            network_max_wait: DEFAULT_NETWORK_WAIT,
            network_initial_backoff: DEFAULT_NETWORK_INITIAL_BACKOFF,
            network_max_backoff: DEFAULT_NETWORK_MAX_BACKOFF,
            network_probe: Arc::new(default_network_probe),
            threads_dir: None,
        }
    }
}

/// Default outbound network/DNS readiness probe using standard library resolution.
pub(crate) fn default_network_probe() -> bool {
    // Prefer a quick TCP check to well-known public anycast endpoints or DNS lookup
    // so Wi-Fi/DHCP bring-up after reboot completes before launching agent turns.
    for addr in ["1.1.1.1:443", "8.8.8.8:443"] {
        if let Ok(mut resolved) = addr.to_socket_addrs()
            && let Some(sock_addr) = resolved.next()
            && std::net::TcpStream::connect_timeout(&sock_addr, Duration::from_secs(1)).is_ok()
        {
            return true;
        }
    }
    false
}

/// Waits with bounded exponential backoff until `probe()` succeeds, the wait
/// budget expires, or `shutdown_signal` is triggered (waking immediately on
/// daemon shutdown).
pub(crate) fn wait_for_network(
    probe: &NetworkProbe,
    max_wait: Duration,
    initial_backoff: Duration,
    max_backoff: Duration,
    shutdown_signal: &ShutdownSignal,
) -> bool {
    let deadline = Instant::now() + max_wait;
    let mut delay = initial_backoff.max(Duration::from_millis(1));
    let cap = max_backoff.max(delay);
    loop {
        if shutdown_signal.wait_timeout(Duration::ZERO) {
            return false;
        }
        if probe() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let sleep_for = delay.min(deadline.saturating_duration_since(now));
        if shutdown_signal.wait_timeout(sleep_for) {
            return false;
        }
        delay = delay.saturating_mul(2).min(cap);
    }
}

/// Formats the attributed system continuation prompt sent to an agent whose
/// turn was interrupted by a host reboot.
pub(crate) fn build_reboot_continue_prompt(
    shutdown_kind: ShutdownKind,
    chat: &ChatRecord,
    handoff_context: Option<&str>,
) -> String {
    let cause = match shutdown_kind {
        ShutdownKind::Graceful => "graceful shutdown",
        ShutdownKind::Upgrade => "daemon upgrade",
        ShutdownKind::Unexpected => "unexpected power loss",
    };
    let tool_line = match &chat.last_tool {
        Some(tool) => format!("Last active tool before interruption: {tool}\n"),
        None => String::new(),
    };
    let mut prompt = format!(
        "{REBOOT_CONTINUE_MARKER}\n\
         The host rebooted ({cause}) while you were working on the user's task.\n\
         Restored working directory: {}\n\
         {tool_line}\
         Important: any pre-reboot background shells, dev servers, or sub-processes are gone, \
         and working tree state may be partial. Inspect `git status` and relevant files first, \
         then continue the user's task from where it left off.",
        chat.cwd
    );
    if let Some(context) = handoff_context {
        prompt.push_str("\n\n");
        prompt.push_str(context);
    }
    prompt
}

/// Runs startup reconciliation:
/// 1. Same-boot reattachment (zero disruption to live holders/workers; bounded retry for dead ones).
/// 2. Cross-boot eager revival (throttled terminals + network-gated auto-continue chats with safety rails).
pub(crate) fn run_startup_revival(
    daemon: Arc<SharedDaemon>,
    config: RevivalConfig,
    previous_shutdown_kind: ShutdownKind,
    holder_events: Sender<HolderEvent>,
    chat_events: Sender<ChatEvent>,
) {
    let current_boot = daemon.boot_id.clone();
    let (same_boot_terms, other_boot_terms, same_boot_chats, other_boot_chats) = {
        let state = daemon.lock_state();
        let same_t = state
            .store
            .terminals_on_boot(&current_boot)
            .unwrap_or_default();
        let other_t = state
            .store
            .terminals_from_other_boot(&current_boot)
            .unwrap_or_default();
        let same_c = state.store.chats_on_boot(&current_boot).unwrap_or_default();
        let other_c = state
            .store
            .chats_from_other_boot(&current_boot)
            .unwrap_or_default();
        (same_t, other_t, same_c, other_c)
    };

    // Phase 1: Same-boot reattachment (synchronous, fast, zero disruption).
    reattach_same_boot_terminals(&daemon, &same_boot_terms, &current_boot, &holder_events);
    reattach_same_boot_chats(
        &daemon,
        &same_boot_chats,
        &config,
        previous_shutdown_kind,
        &chat_events,
    );

    // Phase 2: Different-boot eager revival.
    let total = u32::try_from(
        other_boot_terms
            .len()
            .saturating_add(other_boot_chats.len()),
    )
    .unwrap_or(u32::MAX);
    if total == 0 {
        return;
    }

    let progress = Arc::new(Mutex::new(RevivalStatus {
        total,
        completed: 0,
        failed: 0,
    }));
    daemon.set_revival_progress(RevivalStatus {
        total,
        completed: 0,
        failed: 0,
    });

    revive_reboot_terminals(
        &daemon,
        other_boot_terms,
        &current_boot,
        config.max_concurrent_spawns.max(1),
        &holder_events,
        &progress,
    );

    revive_reboot_chats(
        &daemon,
        other_boot_chats,
        &current_boot,
        &config,
        previous_shutdown_kind,
        &chat_events,
        &progress,
    );
}

fn bump_progress(daemon: &SharedDaemon, progress: &Mutex<RevivalStatus>, succeeded: bool) {
    let snapshot = {
        let mut status = progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if succeeded {
            status.completed = status.completed.saturating_add(1);
        } else {
            status.failed = status.failed.saturating_add(1);
        }
        *status
    };
    daemon.set_revival_progress(snapshot);
}

fn reattach_same_boot_chats(
    daemon: &SharedDaemon,
    chats: &[ChatRecord],
    config: &RevivalConfig,
    previous_shutdown_kind: ShutdownKind,
    chat_events: &Sender<ChatEvent>,
) {
    let mut deferred_recovery: Vec<ChatRecord> = Vec::new();
    for chat in chats {
        if daemon.is_shutting_down() {
            return;
        }
        let _launch_guard = daemon.claim_chat_launch(chat.thread_id);
        let (already_live, has_pending_recovery) = {
            let state = daemon.lock_state();
            (
                state.chats.contains_key(&chat.thread_id),
                recovery_queue::has(&state.store, &chat.thread_id),
            )
        };
        if already_live {
            continue;
        }
        match daemon.chat_launcher.probe_and_attach(&chat.endpoint_id) {
            Ok(Some(attached)) => {
                let pid = attached.pid.or(chat.worker_pid);
                if let Ok(handshaken) =
                    ChatWorkerHandle::connect_and_snapshot(chat.thread_id, attached, false, None)
                {
                    let initial_state = handshaken.initial_state;
                    let registered = daemon.register_revived_chat(
                        &chat.thread_id,
                        &chat.endpoint_id,
                        move |rec| {
                            // Apply the worker's live Snapshot so reattachment
                            // never overwrites current state with stale DB rows.
                            initial_state.apply_to(rec);
                            rec.worker_pid = pid.or(rec.worker_pid);
                            rec.updated_at = now_unix_ms();
                        },
                        Arc::clone(&handshaken.handle),
                        false,
                    );
                    if registered {
                        let _ = handshaken.observer.start(chat_events.clone());
                        if has_pending_recovery
                            && chat.run_state != RunState::Blocked
                            && config.auto_continue_on_reboot
                            && chat.auto_continue
                        {
                            deferred_recovery.push(chat.clone());
                        }
                    }
                }
            }
            Ok(None) | Err(_) => {
                // Release launch guard before calling `attempt_chat_auto_continue`
                // which acquires the per-chat launch guard itself.
                drop(_launch_guard);
                // Dead worker on the same boot: never auto-continue blocked chats;
                // bounded single retry for working/queued/pending-recovery chats.
                let needs_continue = chat.run_state == RunState::Working
                    || !chat.queued_prompts.is_empty()
                    || has_pending_recovery;
                if chat.run_state != RunState::Blocked
                    && needs_continue
                    && config.auto_continue_on_reboot
                    && chat.auto_continue
                {
                    if has_pending_recovery {
                        deferred_recovery.push(chat.clone());
                    } else {
                        let _ = attempt_chat_auto_continue(
                            daemon,
                            chat,
                            &daemon.boot_id,
                            config,
                            previous_shutdown_kind,
                            chat_events,
                        );
                    }
                } else {
                    let _ = daemon.update_revived_chat_if_active(&chat.thread_id, |rec| {
                        rec.worker_pid = None;
                        if matches!(rec.run_state, RunState::Working | RunState::Resuming) {
                            rec.run_state = RunState::Crashed;
                        }
                        rec.updated_at = now_unix_ms();
                    });
                }
            }
        }
    }
    if deferred_recovery.is_empty() {
        return;
    }
    if !wait_for_network(
        &config.network_probe,
        config.network_max_wait,
        config.network_initial_backoff,
        config.network_max_backoff,
        &daemon.shutdown_signal,
    ) {
        return;
    }
    for chat in deferred_recovery {
        if daemon.is_shutting_down() {
            return;
        }
        let _ = attempt_chat_auto_continue(
            daemon,
            &chat,
            &daemon.boot_id,
            config,
            previous_shutdown_kind,
            chat_events,
        );
    }
}

fn revive_reboot_chats(
    daemon: &SharedDaemon,
    chats: Vec<ChatRecord>,
    current_boot: &BootId,
    config: &RevivalConfig,
    previous_shutdown_kind: ShutdownKind,
    chat_events: &Sender<ChatEvent>,
    progress: &Mutex<RevivalStatus>,
) {
    let mut auto_continue_queue = Vec::new();
    for chat in chats {
        if daemon.is_shutting_down() {
            return;
        }
        if chat.run_state == RunState::Blocked {
            recovery_queue::clear(&daemon.lock_state().store, &chat.thread_id);
            // Safety rail: NEVER auto-continue a blocked chat. Resume as idle
            // with an explicit interrupted-approval notice.
            let boot = current_boot.clone();
            let _ = daemon.update_revived_chat_if_active(&chat.thread_id, move |rec| {
                let notice = match rec.blocked_reason.take() {
                    Some(reason)
                        if !reason.is_empty()
                            && !reason.starts_with(INTERRUPTED_APPROVAL_NOTICE) =>
                    {
                        format!("{INTERRUPTED_APPROVAL_NOTICE} ({reason})")
                    }
                    _ => INTERRUPTED_APPROVAL_NOTICE.to_owned(),
                };
                rec.run_state = RunState::Idle;
                rec.blocked_reason = Some(notice);
                rec.worker_pid = None;
                rec.last_boot_id = Some(boot);
                rec.updated_at = now_unix_ms();
            });
            bump_progress(daemon, progress, true);
            continue;
        }

        let has_pending_recovery = {
            let state = daemon.lock_state();
            recovery_queue::has(&state.store, &chat.thread_id)
        };
        let needs_continue = chat.run_state == RunState::Working
            || !chat.queued_prompts.is_empty()
            || has_pending_recovery;
        if needs_continue && config.auto_continue_on_reboot && chat.auto_continue {
            auto_continue_queue.push(chat);
        } else {
            let boot = current_boot.clone();
            let _ = daemon.update_revived_chat_if_active(&chat.thread_id, move |rec| {
                rec.run_state = RunState::Idle;
                rec.worker_pid = None;
                rec.last_boot_id = Some(boot);
                rec.updated_at = now_unix_ms();
            });
            bump_progress(daemon, progress, true);
        }
    }

    if auto_continue_queue.is_empty() {
        return;
    }

    // Durably stash undelivered pre-reboot prompts before waiting on network
    // so waking a chat or restarting the daemon mid-wait never loses them.
    {
        let state = daemon.lock_state();
        for chat in &auto_continue_queue {
            recovery_queue::stash(&state.store, chat.thread_id, &chat.queued_prompts);
        }
    }

    // Network readiness gate before launching any auto-continue agents.
    let network_ready = wait_for_network(
        &config.network_probe,
        config.network_max_wait,
        config.network_initial_backoff,
        config.network_max_backoff,
        &daemon.shutdown_signal,
    );
    if !network_ready {
        if daemon.is_shutting_down() {
            return;
        }
        for chat in auto_continue_queue {
            let kept_live = mark_network_timeout_if_unwoken(daemon, &chat.thread_id, current_boot);
            bump_progress(daemon, progress, kept_live);
        }
        return;
    }

    for chat in auto_continue_queue {
        if daemon.is_shutting_down() {
            return;
        }
        let ok = attempt_chat_auto_continue(
            daemon,
            &chat,
            current_boot,
            config,
            previous_shutdown_kind,
            chat_events,
        );
        bump_progress(daemon, progress, ok);
    }
}

fn attempt_chat_auto_continue(
    daemon: &SharedDaemon,
    chat: &ChatRecord,
    current_boot: &BootId,
    config: &RevivalConfig,
    previous_shutdown_kind: ShutdownKind,
    chat_events: &Sender<ChatEvent>,
) -> bool {
    // Coordinate per-chat launch ownership with `WakeChat` BEFORE claiming or
    // spawning so opening a chat during recovery never races with or stops it.
    let _launch_guard = daemon.claim_chat_launch(chat.thread_id);

    let now = now_unix_ms();
    let turn_id = chat
        .auto_resume_turn_id
        .clone()
        .unwrap_or_else(|| format!("interrupted-{}", chat.thread_id));

    // Atomically check unfinished recovery state, claim the 1-per-turn loop
    // breaker if not already claimed, and record the durable claim under one
    // state-lock acquisition so a crash between claiming and stashing can never
    // strand saved prompts behind a spent loop-breaker claim.
    let claim_result = {
        let mut state = daemon.lock_state();
        let prior_pending = recovery_queue::get(&state.store, &chat.thread_id);
        let claimed = if prior_pending.continuation_claimed {
            true
        } else {
            state
                .store
                .try_claim_auto_resume(&chat.thread_id, &turn_id, now)
                .unwrap_or(false)
        };
        if !claimed {
            None
        } else if let Some(record) = state
            .store
            .get_chat(&chat.thread_id)
            .ok()
            .flatten()
            .filter(|rec| !rec.archived)
        {
            if !record.auto_continue || record.run_state == RunState::Blocked {
                recovery_queue::clear(&state.store, &chat.thread_id);
                return true;
            }
            let live = state.chats.get(&chat.thread_id).cloned();
            let mut pending = prior_pending;
            if pending.prompts.is_empty() && live.is_none() && !chat.queued_prompts.is_empty() {
                pending.prompts = chat.queued_prompts.clone();
            }
            if !pending.prompts.is_empty() {
                recovery_queue::mark_claimed(&state.store, chat.thread_id, &pending.prompts);
                pending.continuation_claimed = true;
            }
            Some((record, live, pending))
        } else {
            recovery_queue::clear(&state.store, &chat.thread_id);
            return true;
        }
    };
    let Some((claimed_record, existing_live_handle, mut pending_recovery)) = claim_result else {
        // Loop breaker (or disabled/blocked/deleted) prevented auto-resume.
        // Never clobber an already-woken live worker, and clear any stale
        // unclaimed recovery prompts for this rejected turn.
        let _ = mark_rejected_auto_resume_if_unwoken(daemon, &chat.thread_id, current_boot);
        return true;
    };
    let mut skip_native_resume = false;
    if let Some(live_handle) = existing_live_handle {
        let settled_state =
            live_handle.wait_until_settled(SESSION_OPEN_TIMEOUT, &daemon.shutdown_signal);
        if daemon.is_shutting_down() {
            // Daemon is shutting down: leave the opening detached worker alive
            // instead of treating the interrupted wait as a failed open.
            return false;
        }
        if matches!(
            settled_state,
            RunState::Resuming | RunState::Crashed | RunState::Exited | RunState::Lost
        ) {
            // A worker spawned earlier (e.g. by WakeChat) failed or timed out
            // opening its session; stop it and go directly to the fresh handoff fallback.
            {
                let mut state = daemon.lock_state();
                if state
                    .chats
                    .get(&claimed_record.thread_id)
                    .is_some_and(|h| h.connection_id == live_handle.connection_id)
                {
                    state.chats.remove(&claimed_record.thread_id);
                }
            }
            live_handle.detach_preserving_worker();
            daemon
                .chat_launcher
                .stop_worker(live_handle.pid, &claimed_record.endpoint_id);
            skip_native_resume = true;
        } else {
            // `WakeChat` already launched/attached a healthy live worker before
            // revival ran; deliver RebootContinue + undelivered pre-reboot
            // prompts directly. Include saved handoff history unless the live
            // worker confirmed the expected pre-reboot session ID.
            let confirmed_sid = live_handle.confirmed_session_id();
            let needs_handoff = match claimed_record.session_id.as_deref() {
                Some(expected) => confirmed_sid.as_deref() != Some(expected),
                None => true,
            };
            let handoff_ctx = if needs_handoff {
                build_handoff_fallback(
                    &claimed_record.thread_id,
                    claimed_record.agent,
                    config.threads_dir.as_deref(),
                )
            } else {
                None
            };
            let prompt = build_reboot_continue_prompt(
                previous_shutdown_kind,
                &claimed_record,
                handoff_ctx.as_deref(),
            );
            // Replay ONLY undelivered recovery prompts; `claimed_record.queued_prompts`
            // holds the live worker's own post-reboot queue and must not be re-sent.
            let live_worker = recovery_queue::DeliveredWorker {
                endpoint_id: claimed_record.endpoint_id.clone(),
                pid: live_handle.pid,
            };
            match recovery_queue::deliver_and_record(
                daemon,
                claimed_record.thread_id,
                live_worker.clone(),
                Some(&live_worker),
                prompt,
                &pending_recovery,
                |text| live_handle.send_prompt_await_ack(text),
            ) {
                recovery_queue::DeliveryOutcome::Completed => {
                    let boot = current_boot.clone();
                    let _ = daemon.update_revived_chat_if_active(
                        &claimed_record.thread_id,
                        move |rec| {
                            rec.run_state = RunState::Working;
                            rec.last_boot_id = Some(boot);
                            rec.updated_at = now_unix_ms();
                        },
                    );
                    return true;
                }
                recovery_queue::DeliveryOutcome::Deferred => {
                    // The woken live worker is healthy (e.g. returned QueueFull);
                    // keep it running so neither accepted prompts nor the user's
                    // live queue are lost. Remaining saved prompts retry once
                    // queue space opens or the worker goes idle.
                    let boot = current_boot.clone();
                    let _ = daemon.update_revived_chat_if_active(
                        &claimed_record.thread_id,
                        move |rec| {
                            rec.last_boot_id = Some(boot);
                            rec.updated_at = now_unix_ms();
                        },
                    );
                    return true;
                }
                recovery_queue::DeliveryOutcome::TransportFailed => {
                    // The woken live worker disconnected or timed out; detach/stop
                    // it, reload any remaining unacked prompts, and fall through to
                    // launch a fresh replacement worker with saved handoff.
                    {
                        let mut state = daemon.lock_state();
                        if state
                            .chats
                            .get(&claimed_record.thread_id)
                            .is_some_and(|h| h.connection_id == live_handle.connection_id)
                        {
                            state.chats.remove(&claimed_record.thread_id);
                        }
                        pending_recovery =
                            recovery_queue::get(&state.store, &claimed_record.thread_id);
                    }
                    live_handle.detach_preserving_worker();
                    daemon
                        .chat_launcher
                        .stop_worker(live_handle.pid, &claimed_record.endpoint_id);
                    skip_native_resume = true;
                }
            }
        }
    }
    daemon.emit_event(EventKind::ChatUpserted(Box::new(claimed_record.clone())));

    if daemon.is_shutting_down() {
        return false;
    }

    // Try native resume when `session_id` is available, waiting for a confirmed
    // session-open result (and matching session_id) so post-Welcome `session/load`
    // failures also fall back cleanly to saved handoff history.
    let native_attempt =
        if !skip_native_resume && let Some(expected_sid) = claimed_record.session_id.as_deref() {
            let spec = SpawnChatSpec {
                thread_id: claimed_record.thread_id,
                endpoint_id: claimed_record.endpoint_id.clone(),
                cwd: claimed_record.cwd.clone(),
                agent: claimed_record.agent,
                adapter: claimed_record.adapter,
                resume_session_id: Some(expected_sid.to_owned()),
                title: claimed_record.title.clone(),
            };
            match daemon.chat_launcher.spawn(&spec) {
                Ok(attached) => {
                    let pid = attached.pid;
                    match ChatWorkerHandle::connect_and_snapshot(
                        claimed_record.thread_id,
                        attached,
                        true,
                        Some(expected_sid),
                    ) {
                        Ok(handshaken) if handshaken.open_outcome == SessionOpenOutcome::Opened => {
                            let prompt = build_reboot_continue_prompt(
                                previous_shutdown_kind,
                                &claimed_record,
                                None,
                            );
                            Some((handshaken, claimed_record.endpoint_id.clone(), prompt))
                        }
                        Ok(failed_worker) => {
                            // Native session/load failed after Welcome: stop the failed
                            // worker and wait for its thread lock to clear before fallback.
                            failed_worker.handle.detach_preserving_worker();
                            daemon
                                .chat_launcher
                                .stop_worker(pid, &claimed_record.endpoint_id);
                            None
                        }
                        Err(_) => {
                            daemon
                                .chat_launcher
                                .stop_worker(pid, &claimed_record.endpoint_id);
                            None
                        }
                    }
                }
                Err(_) => None,
            }
        } else {
            None
        };

    // Whenever native resume is unavailable (`session_id` is None) OR failed
    // (either at spawn time or during post-Welcome `session/load`), launch a
    // fresh worker seeded with saved thread handoff history!
    let (mut handshaken, active_endpoint, final_prompt) = match native_attempt {
        Some(ok) => ok,
        None => {
            if daemon.is_shutting_down() {
                return false;
            }
            let handoff_ctx = build_handoff_fallback(
                &claimed_record.thread_id,
                claimed_record.agent,
                config.threads_dir.as_deref(),
            );
            let fallback_prompt = build_reboot_continue_prompt(
                previous_shutdown_kind,
                &claimed_record,
                handoff_ctx.as_deref(),
            );
            let fallback_endpoint = if claimed_record.session_id.is_some() {
                EndpointId::random()
            } else {
                claimed_record.endpoint_id.clone()
            };
            let fallback_spec = SpawnChatSpec {
                thread_id: claimed_record.thread_id,
                endpoint_id: fallback_endpoint.clone(),
                cwd: claimed_record.cwd.clone(),
                agent: claimed_record.agent,
                adapter: claimed_record.adapter,
                resume_session_id: None,
                title: claimed_record.title.clone(),
            };
            let Ok(attached) = daemon.chat_launcher.spawn(&fallback_spec) else {
                mark_revival_chat_crashed(daemon, &claimed_record.thread_id, current_boot);
                return false;
            };
            let pid = attached.pid;
            match ChatWorkerHandle::connect_and_snapshot(
                claimed_record.thread_id,
                attached,
                true,
                None,
            ) {
                Ok(handshaken) if handshaken.open_outcome == SessionOpenOutcome::Opened => {
                    (handshaken, fallback_endpoint, fallback_prompt)
                }
                Ok(failed_worker) => {
                    failed_worker.handle.detach_preserving_worker();
                    daemon.chat_launcher.stop_worker(pid, &fallback_endpoint);
                    mark_revival_chat_crashed(daemon, &claimed_record.thread_id, current_boot);
                    return false;
                }
                Err(_) => {
                    daemon.chat_launcher.stop_worker(pid, &fallback_endpoint);
                    mark_revival_chat_crashed(daemon, &claimed_record.thread_id, current_boot);
                    return false;
                }
            }
        }
    };

    // Deliver RebootContinue (always on a freshly spawned replacement worker so
    // it receives saved handoff history + reboot instructions) and every
    // undelivered recovery prompt, awaiting worker Acks BEFORE registering.
    let pid = handshaken.handle.pid;
    let target_worker = recovery_queue::DeliveredWorker {
        endpoint_id: active_endpoint.clone(),
        pid,
    };
    let outcome = recovery_queue::deliver_and_record(
        daemon,
        claimed_record.thread_id,
        target_worker,
        None,
        final_prompt,
        &pending_recovery,
        |text| {
            handshaken.send_command_await_ack(sheprd_chat_protocol::Command::Prompt {
                text,
                attachments: Vec::new(),
                origin: None,
            })
        },
    );
    if outcome == recovery_queue::DeliveryOutcome::TransportFailed {
        handshaken.handle.detach_preserving_worker();
        daemon.chat_launcher.stop_worker(pid, &active_endpoint);
        mark_revival_chat_crashed(daemon, &claimed_record.thread_id, current_boot);
        return false;
    }

    let initial_state = handshaken.initial_state;
    let boot = current_boot.clone();
    let endpoint_for_record = active_endpoint.clone();
    let registered = daemon.register_revived_chat(
        &claimed_record.thread_id,
        &active_endpoint,
        move |rec| {
            initial_state.apply_to(rec);
            rec.endpoint_id = endpoint_for_record;
            rec.run_state = RunState::Working;
            rec.worker_pid = pid;
            rec.last_boot_id = Some(boot);
            rec.updated_at = now_unix_ms();
        },
        Arc::clone(&handshaken.handle),
        true,
    );
    if !registered {
        // User deleted or archived the chat while launch was in flight; worker was stopped.
        return true;
    }

    let _ = handshaken.observer.start(chat_events.clone());
    true
}

fn mark_network_timeout_if_unwoken(
    daemon: &SharedDaemon,
    thread_id: &sheprd_daemon::protocol::ThreadId,
    current_boot: &BootId,
) -> bool {
    let _launch_guard = daemon.claim_chat_launch(*thread_id);
    let mut state = daemon.lock_state();
    if state.chats.contains_key(thread_id) {
        return true;
    }
    let Some(mut record) = state
        .store
        .get_chat(thread_id)
        .ok()
        .flatten()
        .filter(|rec| !rec.archived)
    else {
        return true;
    };
    if record.last_boot_id.as_ref() == Some(current_boot) {
        return true;
    }
    record.run_state = RunState::Idle;
    record.worker_pid = None;
    record.last_boot_id = Some(current_boot.clone());
    record.updated_at = now_unix_ms();
    let _ = state.store.upsert_chat(&record);
    let ev = state
        .events
        .publish(EventKind::ChatUpserted(Box::new(record)));
    let _ = state.store.set_event_seq(ev.seq);
    false
}

fn mark_rejected_auto_resume_if_unwoken(
    daemon: &SharedDaemon,
    thread_id: &sheprd_daemon::protocol::ThreadId,
    current_boot: &BootId,
) -> bool {
    let mut state = daemon.lock_state();
    recovery_queue::clear(&state.store, thread_id);
    if state.chats.contains_key(thread_id) {
        return true;
    }
    let Some(mut record) = state
        .store
        .get_chat(thread_id)
        .ok()
        .flatten()
        .filter(|rec| !rec.archived)
    else {
        return true;
    };
    record.run_state = RunState::Idle;
    record.worker_pid = None;
    record.last_boot_id = Some(current_boot.clone());
    record.updated_at = now_unix_ms();
    let _ = state.store.upsert_chat(&record);
    let ev = state
        .events
        .publish(EventKind::ChatUpserted(Box::new(record)));
    let _ = state.store.set_event_seq(ev.seq);
    false
}

fn mark_revival_chat_crashed(
    daemon: &SharedDaemon,
    thread_id: &sheprd_daemon::protocol::ThreadId,
    current_boot: &BootId,
) {
    let boot = current_boot.clone();
    let _ = daemon.update_revived_chat_if_active(thread_id, move |rec| {
        rec.run_state = RunState::Crashed;
        rec.worker_pid = None;
        rec.last_boot_id = Some(boot);
        rec.updated_at = now_unix_ms();
    });
}
