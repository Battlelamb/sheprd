//! Eager boot revival, same-boot zero-disruption reattachment, network
//! readiness gating, and automatic "keep going" continuation with safety rails.

use std::{
    net::ToSocketAddrs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crossbeam_channel::{Sender, bounded};
use sheprd_daemon::{
    boot::BootId,
    paths::DaemonPaths,
    protocol::{
        BootPolicy, ChatRecord, EventKind, RevivalStatus, RunState, ShutdownKind, TerminalRecord,
    },
};

use super::{
    chat::{
        ChatEvent, ChatWorkerHandle, REBOOT_CONTINUE_MARKER, SpawnChatSpec, build_handoff_fallback,
    },
    pty::{HolderEvent, HolderHandle, SpawnPtySpec},
    server::{SharedDaemon, now_unix_ms},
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
/// budget expires, or `shutting_down` is raised.
pub(crate) fn wait_for_network(
    probe: &NetworkProbe,
    max_wait: Duration,
    initial_backoff: Duration,
    max_backoff: Duration,
    shutting_down: &AtomicBool,
) -> bool {
    let deadline = Instant::now() + max_wait;
    let mut delay = initial_backoff.max(Duration::from_millis(1));
    let cap = max_backoff.max(delay);
    loop {
        if shutting_down.load(Ordering::Acquire) {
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
        thread::sleep(sleep_for);
        delay = delay.saturating_mul(2).min(cap);
    }
}

/// Selects the launch specification for reviving `terminal` after an OS reboot.
pub(crate) fn select_reboot_terminal_spec(
    paths: &DaemonPaths,
    current_boot: &BootId,
    terminal: &TerminalRecord,
) -> sheprd_daemon::Result<SpawnPtySpec> {
    let socket_path = paths.pty_socket_path(&terminal.id)?;
    let scrollback_dir = paths.scrollback_dir(&terminal.id)?;

    let (cwd, argv, restore_banner) = if let Some(resume) = &terminal.osc7577
        && !resume.argv.is_empty()
    {
        let cwd = resume
            .cwd
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&terminal.cwd)
            .to_owned();
        (
            cwd,
            resume.argv.clone(),
            Some(format!("── restored after reboot · {} ──", terminal.cwd)),
        )
    } else {
        match terminal.boot_policy {
            BootPolicy::AutoRestart if !terminal.argv.is_empty() => (
                terminal.cwd.clone(),
                terminal.argv.clone(),
                Some(format!(
                    "── restored after reboot (auto-restart) · {} ──",
                    terminal.cwd
                )),
            ),
            BootPolicy::Confirm => {
                let prev = if terminal.argv.is_empty() {
                    "shell".to_owned()
                } else {
                    terminal.argv.join(" ")
                };
                (
                    terminal.cwd.clone(),
                    Vec::new(),
                    Some(format!(
                        "── restored after reboot · {} · previous command: {prev} ──",
                        terminal.cwd
                    )),
                )
            }
            BootPolicy::Shell | BootPolicy::AutoRestart => (
                terminal.cwd.clone(),
                Vec::new(),
                Some(format!("── restored after reboot · {} ──", terminal.cwd)),
            ),
        }
    };

    Ok(SpawnPtySpec {
        terminal_id: terminal.id.clone(),
        socket_path,
        scrollback_dir,
        boot_id: current_boot.clone(),
        cwd,
        argv,
        env: terminal.env.clone(),
        cols: terminal.cols,
        rows: terminal.rows,
        restore_banner,
    })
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

fn reattach_same_boot_terminals(
    daemon: &SharedDaemon,
    terminals: &[TerminalRecord],
    current_boot: &BootId,
    holder_events: &Sender<HolderEvent>,
) {
    for terminal in terminals {
        if daemon.is_shutting_down() {
            return;
        }
        let Ok(socket_path) = daemon.paths.pty_socket_path(&terminal.id) else {
            continue;
        };
        match daemon.pty_launcher.probe_and_attach(&socket_path) {
            Ok(Some(attached)) => {
                let hello = attached.hello.clone();
                if let Ok(handle) = HolderHandle::attach(attached, holder_events.clone()) {
                    let mut updated = terminal.clone();
                    updated.holder_pid = Some(hello.pid);
                    updated.cols = hello.cols;
                    updated.rows = hello.rows;
                    if !hello.cwd.is_empty() {
                        updated.cwd = hello.cwd;
                    }
                    updated.run_state = RunState::Running;
                    updated.last_boot_id = Some(current_boot.clone());
                    updated.updated_at = now_unix_ms();
                    daemon.register_holder(updated, handle);
                }
            }
            Ok(None) | Err(_) => {
                // Dead holder on same boot: revive once (bounded if already crashed).
                if terminal.run_state == RunState::Crashed {
                    continue;
                }
                let mut crashed = terminal.clone();
                crashed.run_state = RunState::Crashed;
                crashed.holder_pid = None;
                crashed.updated_at = now_unix_ms();
                daemon.persist_terminal_and_emit(crashed);

                if let Ok(spec) = select_reboot_terminal_spec(&daemon.paths, current_boot, terminal)
                    && let Ok(attached) = daemon.pty_launcher.spawn(&spec)
                {
                    let pid = attached.hello.pid;
                    if let Ok(handle) = HolderHandle::attach(attached, holder_events.clone()) {
                        let mut revived = terminal.clone();
                        revived.holder_pid = Some(pid);
                        revived.run_state = RunState::Running;
                        revived.last_boot_id = Some(current_boot.clone());
                        revived.updated_at = now_unix_ms();
                        daemon.register_holder(revived, handle);
                    }
                }
            }
        }
    }
}

fn reattach_same_boot_chats(
    daemon: &SharedDaemon,
    chats: &[ChatRecord],
    config: &RevivalConfig,
    previous_shutdown_kind: ShutdownKind,
    chat_events: &Sender<ChatEvent>,
) {
    for chat in chats {
        if daemon.is_shutting_down() {
            return;
        }
        match daemon.chat_launcher.probe_and_attach(&chat.endpoint_id) {
            Ok(Some(attached)) => {
                let pid = attached.pid.or(chat.worker_pid);
                if let Ok(handle) =
                    ChatWorkerHandle::attach(chat.thread_id, attached, chat_events.clone())
                {
                    let mut updated = chat.clone();
                    updated.worker_pid = pid;
                    updated.updated_at = now_unix_ms();
                    daemon.register_chat_worker(updated, handle);
                }
            }
            Ok(None) | Err(_) => {
                // Dead worker on the same boot: never auto-continue blocked chats;
                // bounded single retry for working/queued chats.
                let needs_continue =
                    chat.run_state == RunState::Working || !chat.queued_prompts.is_empty();
                if chat.run_state != RunState::Blocked
                    && needs_continue
                    && config.auto_continue_on_reboot
                    && chat.auto_continue
                {
                    let _ = attempt_chat_auto_continue(
                        daemon,
                        chat,
                        &daemon.boot_id,
                        config,
                        previous_shutdown_kind,
                        chat_events,
                    );
                } else {
                    let mut updated = chat.clone();
                    updated.worker_pid = None;
                    if updated.run_state == RunState::Working
                        || updated.run_state == RunState::Resuming
                    {
                        updated.run_state = RunState::Crashed;
                    }
                    updated.updated_at = now_unix_ms();
                    daemon.persist_chat_and_emit(updated);
                }
            }
        }
    }
}

fn revive_reboot_terminals(
    daemon: &Arc<SharedDaemon>,
    terminals: Vec<TerminalRecord>,
    current_boot: &BootId,
    concurrency: usize,
    holder_events: &Sender<HolderEvent>,
    progress: &Arc<Mutex<RevivalStatus>>,
) {
    if terminals.is_empty() {
        return;
    }
    let worker_count = concurrency.min(terminals.len()).max(1);
    let (work_tx, work_rx) = bounded::<TerminalRecord>(terminals.len());
    for terminal in terminals {
        let _ = work_tx.send(terminal);
    }
    drop(work_tx);

    let mut handles = Vec::with_capacity(worker_count);
    for idx in 0..worker_count {
        let rx = work_rx.clone();
        let daemon = Arc::clone(daemon);
        let current_boot = current_boot.clone();
        let holder_events = holder_events.clone();
        let progress = Arc::clone(progress);
        if let Ok(handle) = thread::Builder::new()
            .name(format!("daemon-revive-pty-{idx}"))
            .spawn(move || {
                while let Ok(terminal) = rx.recv() {
                    if daemon.is_shutting_down() {
                        break;
                    }
                    let revived =
                        revive_one_terminal(&daemon, &terminal, &current_boot, &holder_events);
                    bump_progress(&daemon, &progress, revived);
                }
            })
        {
            handles.push(handle);
        }
    }
    for handle in handles {
        let _ = handle.join();
    }
}

fn revive_one_terminal(
    daemon: &SharedDaemon,
    terminal: &TerminalRecord,
    current_boot: &BootId,
    holder_events: &Sender<HolderEvent>,
) -> bool {
    let spec = match select_reboot_terminal_spec(&daemon.paths, current_boot, terminal) {
        Ok(spec) => spec,
        Err(_) => {
            let mut failed = terminal.clone();
            failed.run_state = RunState::Crashed;
            failed.holder_pid = None;
            failed.last_boot_id = Some(current_boot.clone());
            failed.updated_at = now_unix_ms();
            daemon.persist_terminal_and_emit(failed);
            return false;
        }
    };
    match daemon.pty_launcher.spawn(&spec) {
        Ok(attached) => {
            let pid = attached.hello.pid;
            match HolderHandle::attach(attached, holder_events.clone()) {
                Ok(handle) => {
                    let mut updated = terminal.clone();
                    updated.holder_pid = Some(pid);
                    updated.run_state = RunState::Running;
                    updated.last_boot_id = Some(current_boot.clone());
                    updated.exit_code = None;
                    updated.updated_at = now_unix_ms();
                    daemon.register_holder(updated, handle);
                    true
                }
                Err(_) => {
                    let mut failed = terminal.clone();
                    failed.run_state = RunState::Crashed;
                    failed.holder_pid = None;
                    failed.last_boot_id = Some(current_boot.clone());
                    failed.updated_at = now_unix_ms();
                    daemon.persist_terminal_and_emit(failed);
                    false
                }
            }
        }
        Err(_) => {
            let mut failed = terminal.clone();
            failed.run_state = RunState::Crashed;
            failed.holder_pid = None;
            failed.last_boot_id = Some(current_boot.clone());
            failed.updated_at = now_unix_ms();
            daemon.persist_terminal_and_emit(failed);
            false
        }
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
            // Safety rail: NEVER auto-continue a blocked chat. Resume as idle
            // with an explicit interrupted-approval notice.
            let mut updated = chat;
            let notice = match updated.blocked_reason.take() {
                Some(reason)
                    if !reason.is_empty() && !reason.starts_with(INTERRUPTED_APPROVAL_NOTICE) =>
                {
                    format!("{INTERRUPTED_APPROVAL_NOTICE} ({reason})")
                }
                _ => INTERRUPTED_APPROVAL_NOTICE.to_owned(),
            };
            updated.run_state = RunState::Idle;
            updated.blocked_reason = Some(notice);
            updated.worker_pid = None;
            updated.last_boot_id = Some(current_boot.clone());
            updated.updated_at = now_unix_ms();
            daemon.persist_chat_and_emit(updated);
            bump_progress(daemon, progress, true);
            continue;
        }

        let needs_continue = chat.run_state == RunState::Working || !chat.queued_prompts.is_empty();
        if needs_continue && config.auto_continue_on_reboot && chat.auto_continue {
            auto_continue_queue.push(chat);
        } else {
            let mut updated = chat;
            updated.run_state = RunState::Idle;
            updated.worker_pid = None;
            updated.last_boot_id = Some(current_boot.clone());
            updated.updated_at = now_unix_ms();
            daemon.persist_chat_and_emit(updated);
            bump_progress(daemon, progress, true);
        }
    }

    if auto_continue_queue.is_empty() {
        return;
    }

    // Network readiness gate before launching any auto-continue agents.
    let network_ready = wait_for_network(
        &config.network_probe,
        config.network_max_wait,
        config.network_initial_backoff,
        config.network_max_backoff,
        &daemon.shutting_down,
    );
    if !network_ready {
        for mut chat in auto_continue_queue {
            chat.run_state = RunState::Idle;
            chat.worker_pid = None;
            chat.last_boot_id = Some(current_boot.clone());
            chat.updated_at = now_unix_ms();
            daemon.persist_chat_and_emit(chat);
            bump_progress(daemon, progress, false);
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
    let now = now_unix_ms();
    let turn_id = chat
        .auto_resume_turn_id
        .clone()
        .unwrap_or_else(|| format!("interrupted-{}", chat.thread_id));

    // Enforce atomic 1-per-turn loop breaker in SQLite.
    let claimed = {
        let mut state = daemon.lock_state();
        state
            .store
            .try_claim_auto_resume(&chat.thread_id, &turn_id, now)
            .unwrap_or(false)
    };
    if !claimed {
        // Loop breaker (or disabled/blocked) prevented a second auto-resume.
        let mut idle = {
            let state = daemon.lock_state();
            state
                .store
                .get_chat(&chat.thread_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| chat.clone())
        };
        idle.run_state = RunState::Idle;
        idle.worker_pid = None;
        idle.last_boot_id = Some(current_boot.clone());
        idle.updated_at = now_unix_ms();
        daemon.persist_chat_and_emit(idle);
        return true;
    }

    // Re-read the claimed record so `auto_resume_turn_id` and `auto_resume_count` stay intact.
    let claimed_record = {
        let state = daemon.lock_state();
        state
            .store
            .get_chat(&chat.thread_id)
            .ok()
            .flatten()
            .unwrap_or_else(|| chat.clone())
    };
    daemon.emit_event(EventKind::ChatUpserted(Box::new(claimed_record.clone())));

    let continue_prompt =
        build_reboot_continue_prompt(previous_shutdown_kind, &claimed_record, None);
    let spec = SpawnChatSpec {
        thread_id: claimed_record.thread_id,
        endpoint_id: claimed_record.endpoint_id.clone(),
        cwd: claimed_record.cwd.clone(),
        agent: claimed_record.agent,
        adapter: claimed_record.adapter,
        resume_session_id: claimed_record.session_id.clone(),
        continue_from: None,
        title: claimed_record.title.clone(),
    };

    // Attempt native resume first; if native resume fails, fall back to a
    // fresh session seeded with `sheprd_chat_protocol::handoff` transcript context.
    let (attached, final_prompt) = match daemon.chat_launcher.spawn(&spec) {
        Ok(attached) => (attached, continue_prompt),
        Err(_) if spec.resume_session_id.is_some() => {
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
            let mut fallback_spec = spec;
            fallback_spec.resume_session_id = None;
            match daemon.chat_launcher.spawn(&fallback_spec) {
                Ok(attached) => (attached, fallback_prompt),
                Err(_) => {
                    let mut failed = claimed_record;
                    failed.run_state = RunState::Crashed;
                    failed.worker_pid = None;
                    failed.last_boot_id = Some(current_boot.clone());
                    failed.updated_at = now_unix_ms();
                    daemon.persist_chat_and_emit(failed);
                    return false;
                }
            }
        }
        Err(_) => {
            let mut failed = claimed_record;
            failed.run_state = RunState::Crashed;
            failed.worker_pid = None;
            failed.last_boot_id = Some(current_boot.clone());
            failed.updated_at = now_unix_ms();
            daemon.persist_chat_and_emit(failed);
            return false;
        }
    };

    let pid = attached.pid;
    let handle =
        match ChatWorkerHandle::attach(claimed_record.thread_id, attached, chat_events.clone()) {
            Ok(handle) => handle,
            Err(_) => {
                let mut failed = claimed_record;
                failed.run_state = RunState::Crashed;
                failed.worker_pid = None;
                failed.last_boot_id = Some(current_boot.clone());
                failed.updated_at = now_unix_ms();
                daemon.persist_chat_and_emit(failed);
                return false;
            }
        };

    // Deliver the attributed RebootContinue prompt, then preserve queued user prompts in order.
    let _ = handle.send_prompt(final_prompt);
    for queued in &claimed_record.queued_prompts {
        let _ = handle.send_prompt(queued.clone());
    }

    let mut updated = claimed_record;
    updated.run_state = RunState::Working;
    updated.worker_pid = pid;
    updated.last_boot_id = Some(current_boot.clone());
    updated.updated_at = now_unix_ms();
    daemon.register_chat_worker(updated, handle);
    true
}
