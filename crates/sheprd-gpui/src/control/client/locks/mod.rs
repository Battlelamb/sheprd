//! `sheprd lock`: path-scoped advisory file locks and automatic agent hooks.

pub(crate) mod bash_git;
pub(crate) mod hook;

use super::{Context, Output, exit, unexpected};
use crate::{
    cli::control::{LockCommand, LockHooksCommand},
    control::protocol::{
        ErrorCode, Request, Response,
        locks::{
            LockConflict, LockEntry, LockOp, LockProvenance, LockWaiterInfo, RecentLockEntry, Reply,
        },
    },
};
use bash_git::checkout_root_or_cwd;
use sheprd_client::herdr::AgentKind;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Chunk duration for `--wait` progress updates on stderr. Inside each chunk,
/// the request parks on the server's `Watches` for instant wakeup (<50ms).
const PROGRESS_CHUNK_SECONDS: u64 = 5;

pub(super) fn resolve_absolute(path: &Path, cwd: &Path) -> crate::Result<String> {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let abs = std::path::absolute(&joined)?;
    abs.into_os_string()
        .into_string()
        .map_err(|_| crate::Error::InvalidLocalPage)
}

fn resolve_paths(paths: &[PathBuf], cwd: &Path) -> crate::Result<Vec<String>> {
    paths.iter().map(|p| resolve_absolute(p, cwd)).collect()
}

/// Sends `LockOp::Claim` with server-side parking in 5s chunks so the CLI gets
/// instant wakeup on release, immediate rejection on deadlock, and periodic
/// stderr progress updates (including `holder=blocked`) without polluting `--json`.
pub(super) fn claim_with_wait(
    context: &Context,
    paths: Vec<String>,
    wait_seconds: u64,
    reason: Option<String>,
    provenance: LockProvenance,
    print_progress: bool,
) -> crate::Result<Response> {
    if wait_seconds == 0 {
        return context.call(
            Request::Lock,
            LockOp::Claim {
                paths,
                wait_seconds: 0,
                reason,
                provenance,
            },
        );
    }

    let deadline = Instant::now() + Duration::from_secs(wait_seconds);
    let mut waited_any = false;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
        let chunk = remaining.clamp(1, PROGRESS_CHUNK_SECONDS);
        let result = context.call(
            Request::Lock,
            LockOp::Claim {
                paths: paths.clone(),
                wait_seconds: chunk,
                reason: reason.clone(),
                provenance,
            },
        );
        match result {
            Ok(Response::Lock {
                reply: Reply::Claimed { locks, waited },
            }) => {
                return Ok(Response::Lock {
                    reply: Reply::Claimed {
                        locks,
                        waited: waited || waited_any,
                    },
                });
            }
            Err(crate::Error::Control(crate::control::Error::Rejected {
                code: ErrorCode::Busy,
                ref message,
            })) if Instant::now() < deadline => {
                waited_any = true;
                if print_progress {
                    eprintln!("Waiting for file lock: {message}");
                }
            }
            other => return other,
        }
    }
}

pub(super) fn run(command: LockCommand, context: &Context) -> crate::Result<Output> {
    let cwd = std::env::current_dir()?;
    match command {
        LockCommand::Claim {
            paths,
            all,
            wait,
            reason,
            hook,
        } => {
            let resolved = if all {
                let root = checkout_root_or_cwd(&cwd);
                vec![resolve_absolute(&root, &cwd)?]
            } else {
                resolve_paths(&paths, &cwd)?
            };
            let provenance = if hook {
                LockProvenance::Hook
            } else {
                LockProvenance::Manual
            };
            match claim_with_wait(context, resolved, wait, reason, provenance, true)? {
                Response::Lock {
                    reply: reply @ Reply::Claimed { .. },
                } => {
                    let text = match &reply {
                        Reply::Claimed { locks, waited } => format_claimed(locks, *waited),
                        _ => String::new(),
                    };
                    Output::data(text, &reply)
                }
                response => Err(unexpected(response)),
            }
        }
        LockCommand::Release {
            paths,
            all,
            hook_only,
        } => {
            let resolved = if all {
                Vec::new()
            } else {
                resolve_paths(&paths, &cwd)?
            };
            match context.call(
                Request::Lock,
                LockOp::Release {
                    paths: resolved,
                    all,
                    hook_only,
                },
            )? {
                Response::Lock {
                    reply: reply @ Reply::Released { .. },
                } => {
                    let text = match &reply {
                        Reply::Released { paths } if paths.is_empty() => {
                            "No matching locks held by this pane".to_owned()
                        }
                        Reply::Released { paths } => {
                            format!("Released {} lock(s): {}", paths.len(), paths.join(", "))
                        }
                        _ => String::new(),
                    };
                    Output::data(text, &reply)
                }
                response => Err(unexpected(response)),
            }
        }
        LockCommand::List { all, recent } => {
            let root = (!all)
                .then(|| resolve_absolute(&checkout_root_or_cwd(&cwd), &cwd))
                .transpose()?;
            match context.call(
                Request::Lock,
                LockOp::List {
                    all,
                    root,
                    include_recent: recent,
                },
            )? {
                Response::Lock {
                    reply: reply @ Reply::Listed { .. },
                } => {
                    let (empty, text) = match &reply {
                        Reply::Listed {
                            locks,
                            waiters,
                            recent,
                        } => (
                            locks.is_empty() && waiters.is_empty() && recent.is_empty(),
                            format_list(locks, waiters, recent),
                        ),
                        _ => (true, String::new()),
                    };
                    let output = Output::data(text, &reply)?;
                    Ok(if empty { output.nothing() } else { output })
                }
                response => Err(unexpected(response)),
            }
        }
        LockCommand::Check { paths } => {
            let resolved = resolve_paths(&paths, &cwd)?;
            match context.call(Request::Lock, LockOp::Check { paths: resolved })? {
                Response::Lock {
                    reply: reply @ Reply::Checked { .. },
                } => {
                    let (available, text) = match &reply {
                        Reply::Checked {
                            available,
                            conflicts,
                            recent,
                        } => (*available, format_check(*available, conflicts, recent)),
                        _ => (true, String::new()),
                    };
                    let mut output = Output::data(text, &reply)?;
                    if !available {
                        output.status = exit::BUSY;
                    }
                    Ok(output)
                }
                response => Err(unexpected(response)),
            }
        }
        LockCommand::Unlock { paths, force } => {
            let resolved = resolve_paths(&paths, &cwd)?;
            match context.call(
                Request::Lock,
                LockOp::Unlock {
                    paths: resolved,
                    force,
                },
            )? {
                Response::Lock {
                    reply: reply @ Reply::Unlocked { .. },
                } => {
                    let text = match &reply {
                        Reply::Unlocked { message, .. } => message.clone(),
                        _ => String::new(),
                    };
                    Output::data(text, &reply)
                }
                response => Err(unexpected(response)),
            }
        }
        LockCommand::Hook(_) => Ok(Output::message("Use `sheprd lock hook` directly")),
        LockCommand::Hooks(LockHooksCommand::Install { agent }) => install_hooks(&agent),
    }
}

fn install_hooks(agent_name: &str) -> crate::Result<Output> {
    let agent = match AgentKind::parse(agent_name) {
        Some(agent @ (AgentKind::Claude | AgentKind::Codex | AgentKind::Opencode)) => agent,
        _ => {
            return Err(crate::control::Error::Rejected {
                code: ErrorCode::InvalidRequest,
                message: format!(
                    "Unsupported agent `{agent_name}` for lock hooks (expected claude, codex, or opencode)"
                ),
            }
            .into());
        }
    };
    let home = crate::config::home()?;
    let sheprd_bin = std::env::current_exe().ok().map(|p| p.into_os_string());
    sheprd_client::herdr::sessions::install::run_locks(agent, &home, |key| {
        if key == "SHEPRD_BINARY" {
            std::env::var_os(key).or_else(|| sheprd_bin.clone())
        } else {
            std::env::var_os(key)
        }
    })
    .map_err(|error| crate::control::Error::Rejected {
        code: ErrorCode::Failed,
        message: format!("Could not install lock hooks for {}: {error}", agent.name()),
    })?;
    Ok(Output::message(format!(
        "Installed Sheprd file-lock hooks for {}. Enable with `sheprd config set locks.auto_hooks true`.",
        agent.name()
    )))
}

fn format_claimed(locks: &[LockEntry], waited: bool) -> String {
    let paths: Vec<&str> = locks.iter().map(|l| l.path.as_str()).collect();
    let suffix = if waited { " (after waiting)" } else { "" };
    format!(
        "Claimed {} lock(s){suffix}: {}",
        locks.len(),
        paths.join(", ")
    )
}

fn format_age(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s ago")
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else {
        format!("{}h {}m ago", seconds / 3600, (seconds % 3600) / 60)
    }
}

fn format_recent_line(entry: &RecentLockEntry) -> String {
    let mut line = format!(
        "RECENT\t{}\t{}\t{}\t{}\t{}",
        entry.path,
        entry.owner.display_name(),
        entry.provenance.name(),
        entry.outcome.name(),
        format_age(entry.released_seconds_ago),
    );
    if let Some(reason) = &entry.reason {
        line.push_str(&format!("\t{reason}"));
    }
    line
}

fn format_list(
    locks: &[LockEntry],
    waiters: &[LockWaiterInfo],
    recent: &[RecentLockEntry],
) -> String {
    if locks.is_empty() && waiters.is_empty() && recent.is_empty() {
        return "No active file locks".to_owned();
    }
    let mut lines = Vec::new();
    for lock in locks {
        let mut line = format!(
            "{}\t{}\t{}\t{}s",
            lock.path,
            lock.owner.display_name(),
            lock.provenance.name(),
            lock.remaining_seconds
        );
        if lock.owner.blocked {
            line.push_str("\tblocked");
        }
        if let Some(reason) = &lock.reason {
            line.push_str(&format!("\t{reason}"));
        }
        lines.push(line);
    }
    for waiter in waiters {
        let blockers = waiter
            .blocked_by
            .iter()
            .map(|b| b.display_name())
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "WAITING\t{}\t{}\t{}s\tblocked by {}",
            waiter.owner.display_name(),
            waiter.paths.join(", "),
            waiter.waiting_seconds,
            blockers
        ));
    }
    for entry in recent {
        lines.push(format_recent_line(entry));
    }
    lines.join("\n")
}

fn format_check(available: bool, conflicts: &[LockConflict], recent: &[RecentLockEntry]) -> String {
    let mut lines = Vec::new();
    if available {
        lines.push("Available".to_owned());
    } else {
        for c in conflicts {
            let blocked = if c.holder.blocked {
                " [holder=blocked]"
            } else {
                ""
            };
            lines.push(format!(
                "{} conflicts with {} held by {} ({}, {}s left){blocked}",
                c.requested_path,
                c.held_path,
                c.holder.display_name(),
                c.provenance.name(),
                c.remaining_seconds
            ));
        }
    }
    for entry in recent {
        let reason = entry
            .reason
            .as_deref()
            .map(|r| format!(", reason: {r}"))
            .unwrap_or_default();
        lines.push(format!(
            "Recently locked: {} by {} ({}, {}, {}{reason})",
            entry.path,
            entry.owner.display_name(),
            entry.provenance.name(),
            entry.outcome.name(),
            format_age(entry.released_seconds_ago),
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests;
