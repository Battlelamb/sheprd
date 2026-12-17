//! Same-boot terminal reattachment and throttled cross-boot terminal revival.

use std::{
    sync::{Arc, Mutex},
    thread,
};

use crossbeam_channel::{Sender, bounded};
use sheprd_daemon::{
    boot::BootId,
    paths::DaemonPaths,
    protocol::{BootPolicy, RevivalStatus, RunState, TerminalRecord},
};

use super::bump_progress;
use crate::daemon::{
    pty::{HolderEvent, HolderHandle, SpawnPtySpec},
    server::{SharedDaemon, now_unix_ms},
};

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

pub(super) fn reattach_same_boot_terminals(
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
                if let Ok((handle, observer)) = HolderHandle::prepare(attached) {
                    let boot = current_boot.clone();
                    if daemon.register_revived_holder(
                        &terminal.id,
                        move |rec| {
                            rec.holder_pid = Some(hello.pid);
                            rec.cols = hello.cols;
                            rec.rows = hello.rows;
                            if !hello.cwd.is_empty() {
                                rec.cwd = hello.cwd;
                            }
                            rec.run_state = RunState::Running;
                            rec.last_boot_id = Some(boot);
                            rec.updated_at = now_unix_ms();
                        },
                        handle,
                        false,
                    ) {
                        let _ = observer.start(holder_events.clone());
                    }
                }
            }
            Ok(None) | Err(_) => {
                // Dead holder on same boot: do not relaunch terminals that
                // exited normally, and bound crash recovery to one attempt.
                if matches!(terminal.run_state, RunState::Crashed | RunState::Exited) {
                    continue;
                }
                if !daemon.update_revived_terminal_if_active(&terminal.id, |rec| {
                    rec.run_state = RunState::Crashed;
                    rec.holder_pid = None;
                    rec.updated_at = now_unix_ms();
                }) {
                    continue;
                }

                if let Ok(spec) = select_reboot_terminal_spec(&daemon.paths, current_boot, terminal)
                    && let Ok(attached) = daemon.pty_launcher.spawn(&spec)
                {
                    let pid = attached.hello.pid;
                    if let Ok((handle, observer)) = HolderHandle::prepare(attached) {
                        let boot = current_boot.clone();
                        if daemon.register_revived_holder(
                            &terminal.id,
                            move |rec| {
                                rec.holder_pid = Some(pid);
                                rec.run_state = RunState::Running;
                                rec.last_boot_id = Some(boot);
                                rec.updated_at = now_unix_ms();
                            },
                            handle,
                            true,
                        ) {
                            let _ = observer.start(holder_events.clone());
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn revive_reboot_terminals(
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
    // Re-check before spawning so a terminal closed right after startup is skipped.
    let still_active = {
        let state = daemon.lock_state();
        state
            .store
            .get_terminal(&terminal.id)
            .ok()
            .flatten()
            .is_some_and(|rec| !rec.closed)
    };
    if !still_active {
        return true;
    }

    let spec = match select_reboot_terminal_spec(&daemon.paths, current_boot, terminal) {
        Ok(spec) => spec,
        Err(_) => {
            let boot = current_boot.clone();
            let _ = daemon.update_revived_terminal_if_active(&terminal.id, move |rec| {
                rec.run_state = RunState::Crashed;
                rec.holder_pid = None;
                rec.last_boot_id = Some(boot);
                rec.updated_at = now_unix_ms();
            });
            return false;
        }
    };
    match daemon.pty_launcher.spawn(&spec) {
        Ok(attached) => {
            let pid = attached.hello.pid;
            match HolderHandle::prepare(attached) {
                Ok((handle, observer)) => {
                    let boot = current_boot.clone();
                    if daemon.register_revived_holder(
                        &terminal.id,
                        move |rec| {
                            rec.holder_pid = Some(pid);
                            rec.run_state = RunState::Running;
                            rec.last_boot_id = Some(boot);
                            rec.exit_code = None;
                            rec.updated_at = now_unix_ms();
                        },
                        handle,
                        true,
                    ) {
                        let _ = observer.start(holder_events.clone());
                    }
                    true
                }
                Err(_) => {
                    let boot = current_boot.clone();
                    let _ = daemon.update_revived_terminal_if_active(&terminal.id, move |rec| {
                        rec.run_state = RunState::Crashed;
                        rec.holder_pid = None;
                        rec.last_boot_id = Some(boot);
                        rec.updated_at = now_unix_ms();
                    });
                    false
                }
            }
        }
        Err(_) => {
            let boot = current_boot.clone();
            let _ = daemon.update_revived_terminal_if_active(&terminal.id, move |rec| {
                rec.run_state = RunState::Crashed;
                rec.holder_pid = None;
                rec.last_boot_id = Some(boot);
                rec.updated_at = now_unix_ms();
            });
            false
        }
    }
}
