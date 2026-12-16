//! Eager post-reboot shell revival planner and scrollback replay preparation.
//!
//! When the host OS reboots (`current_boot_id() != terminal.last_boot_id`),
//! each non-closed terminal is revived deterministically according to:
//!
//! 1. Valid signed OSC 7577 [`ResumeCommand`] → launch that resume command in
//!    the saved working directory.
//! 2. [`BootPolicy::AutoRestart`] → relaunch the recorded `argv` in the saved
//!    working directory.
//! 3. [`BootPolicy::Confirm`] → launch the login shell in the saved working
//!    directory with a pre-prompt hint banner naming the previous command.
//! 4. [`BootPolicy::Shell`] (default) → launch the login shell in the saved
//!    working directory with a subtle restore divider
//!    (`── restored after reboot · <cwd> ──`) appended after sanitized
//!    pre-reboot scrollback.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use sheprd_daemon::{
    boot::BootId,
    paths::DaemonPaths,
    protocol::{BootPolicy, ResumeCommand, TerminalId, TerminalRecord},
    scrollback::{DEFAULT_SEGMENT_BYTES, RingLog, sanitize_replay},
};

use super::{
    Result,
    client::{DetachedHolderHandle, DetachedHolderSpec, spawn_detached_holder},
    host::{default_login_shell, normalize_dimensions},
};

const SEGMENT_NAMES: [&str; 2] = ["a.log", "b.log"];

/// Which revival rule was selected for a terminal after reboot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RevivalStrategy {
    AutoRestart,
    Confirm,
    Osc7577Resume,
    Shell,
}

/// Pure, deterministic launch plan produced for one terminal on boot revival.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RevivalPlan {
    pub argv: Vec<String>,
    /// Optional ANSI-formatted restore divider or confirm hint appended after
    /// sanitized prior scrollback.
    pub banner: Option<String>,
    pub cols: u16,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub has_prior_scrollback: bool,
    pub rows: u16,
    pub strategy: RevivalStrategy,
    pub terminal_id: TerminalId,
}

/// Computes the exact post-reboot launch plan for `record`.
pub(crate) fn build_revival_plan(
    record: &TerminalRecord,
    has_prior_scrollback: bool,
    login_shell: &[String],
) -> RevivalPlan {
    let (cols, rows) = normalize_dimensions(record.cols, record.rows);
    let shell_argv = if login_shell.is_empty() {
        default_login_shell()
    } else {
        login_shell.to_vec()
    };

    if let Some(resume) = record.osc7577.as_ref().filter(|cmd| is_valid_resume(cmd)) {
        let cwd = resume
            .cwd
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .unwrap_or(&record.cwd);
        let banner = has_prior_scrollback.then(|| format_restore_divider(cwd));
        return RevivalPlan {
            argv: resume.argv.clone(),
            banner,
            cols,
            cwd: PathBuf::from(cwd),
            env: record.env.clone(),
            has_prior_scrollback,
            rows,
            strategy: RevivalStrategy::Osc7577Resume,
            terminal_id: record.id.clone(),
        };
    }

    match record.boot_policy {
        BootPolicy::AutoRestart if is_valid_argv(&record.argv) => {
            let banner = has_prior_scrollback.then(|| format_restore_divider(&record.cwd));
            RevivalPlan {
                argv: record.argv.clone(),
                banner,
                cols,
                cwd: PathBuf::from(&record.cwd),
                env: record.env.clone(),
                has_prior_scrollback,
                rows,
                strategy: RevivalStrategy::AutoRestart,
                terminal_id: record.id.clone(),
            }
        }
        BootPolicy::Confirm => RevivalPlan {
            argv: shell_argv,
            banner: Some(format_confirm_banner(&record.cwd, &record.argv)),
            cols,
            cwd: PathBuf::from(&record.cwd),
            env: record.env.clone(),
            has_prior_scrollback,
            rows,
            strategy: RevivalStrategy::Confirm,
            terminal_id: record.id.clone(),
        },
        BootPolicy::Shell | BootPolicy::AutoRestart => RevivalPlan {
            argv: shell_argv,
            banner: Some(format_restore_divider(&record.cwd)),
            cols,
            cwd: PathBuf::from(&record.cwd),
            env: record.env.clone(),
            has_prior_scrollback,
            rows,
            strategy: RevivalStrategy::Shell,
            terminal_id: record.id.clone(),
        },
    }
}

/// Formats the dim restore divider shown between sanitized pre-reboot scrollback
/// and the revived shell prompt.
pub(crate) fn format_restore_divider(cwd: &str) -> String {
    let clean_cwd = strip_control(cwd);
    format!("\r\n\x1b[2m── restored after reboot · {clean_cwd} ──\x1b[0m\r\n")
}

/// Formats the pre-prompt hint banner for [`BootPolicy::Confirm`], naming the
/// command that was running before the reboot.
pub(crate) fn format_confirm_banner(cwd: &str, previous_argv: &[String]) -> String {
    let clean_cwd = strip_control(cwd);
    let clean_cmd = previous_argv
        .iter()
        .map(|arg| strip_control(arg))
        .filter(|arg| !arg.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if clean_cmd.is_empty() {
        return format_restore_divider(cwd);
    }
    format!(
        "\r\n\x1b[2m── restored after reboot · {clean_cwd} ──\r\nprevious command: {clean_cmd}\x1b[0m\r\n"
    )
}

/// Returns `true` if `scrollback_dir` already exists and holds non-empty
/// pre-reboot scrollback bytes.
pub(crate) fn has_prior_scrollback(scrollback_dir: &Path) -> bool {
    if !scrollback_dir.exists() {
        return false;
    }
    RingLog::open(scrollback_dir).is_ok_and(|ring| !ring.is_empty())
}

/// Rewrites `scrollback_dir`'s ring-log so pre-reboot output is sanitized via
/// [`sanitize_replay`] (stripping device queries and exiting alt-screen) and
/// followed immediately by `plan.banner` before the revived shell writes its
/// fresh prompt.
pub(crate) fn prepare_revived_scrollback(scrollback_dir: &Path, plan: &RevivalPlan) -> Result<u64> {
    prepare_revived_scrollback_with_segment_size(scrollback_dir, plan, DEFAULT_SEGMENT_BYTES)
}

/// [`prepare_revived_scrollback`] with a custom segment size cap (for tests).
pub(crate) fn prepare_revived_scrollback_with_segment_size(
    scrollback_dir: &Path,
    plan: &RevivalPlan,
    segment_bytes: u64,
) -> Result<u64> {
    rewrite_scrollback_with_banner(scrollback_dir, plan.banner.as_deref(), segment_bytes)
}

/// Sanitizes any pre-existing scrollback in `scrollback_dir` and appends a dim
/// restore banner atomically before a revived `pty-holder` opens the ring-log.
pub(crate) fn apply_restore_banner(scrollback_dir: &Path, banner: &str) -> Result<u64> {
    let clean = strip_control(banner);
    let formatted = (!clean.is_empty()).then(|| format!("\r\n\x1b[2m{clean}\x1b[0m\r\n"));
    rewrite_scrollback_with_banner(scrollback_dir, formatted.as_deref(), DEFAULT_SEGMENT_BYTES)
}

fn rewrite_scrollback_with_banner(
    scrollback_dir: &Path,
    banner: Option<&str>,
    segment_bytes: u64,
) -> Result<u64> {
    let prior_raw = if scrollback_dir.exists() {
        let existing = RingLog::open_with_segment_size(scrollback_dir, segment_bytes)?;
        existing.read_all()?
    } else {
        Vec::new()
    };

    let sanitized = sanitize_replay(&prior_raw);
    sheprd_daemon::paths::ensure_private_dir(scrollback_dir)?;

    // Write and flush the replacement segments in a sibling staging directory
    // before touching the original history so a write failure or crash cannot
    // erase the saved scrollback.
    let nonce = uuid::Uuid::new_v4().simple();
    let staging_dir = scrollback_dir.join(format!(".revive-stage-{nonce}"));
    let backup_dir = scrollback_dir.join(format!(".revive-backup-{nonce}"));
    let _staging_guard = TempDirGuard(staging_dir.clone());
    let _backup_guard = TempDirGuard(backup_dir.clone());

    let seq = {
        let mut staged = RingLog::open_with_segment_size(&staging_dir, segment_bytes)?;
        if !sanitized.is_empty() {
            staged.append(&sanitized)?;
        }
        if let Some(banner) = banner {
            staged.append(banner.as_bytes())?;
        }
        staged.flush()?;
        staged.ring_seq()
    };

    swap_staged_segments(scrollback_dir, &staging_dir, &backup_dir)?;
    Ok(seq)
}

/// Executes eager post-reboot revival for one persisted [`TerminalRecord`]:
/// builds its [`RevivalPlan`], prepares sanitized scrollback + restore banner
/// in its `RingLog`, and launches a detached `pty-holder` stamped with `boot_id`.
#[allow(dead_code)]
pub(crate) fn revive_terminal_holder(
    paths: &DaemonPaths,
    record: &TerminalRecord,
    boot_id: BootId,
    holder_bin: Option<&Path>,
) -> Result<(RevivalPlan, DetachedHolderHandle)> {
    paths.ensure_layout()?;
    let scrollback_dir = paths.scrollback_dir(&record.id)?;
    let socket_path = paths.pty_socket_path(&record.id)?;
    let prior = has_prior_scrollback(&scrollback_dir);
    let plan = build_revival_plan(record, prior, &default_login_shell());
    prepare_revived_scrollback(&scrollback_dir, &plan)?;

    let mut spec = DetachedHolderSpec::new(
        plan.terminal_id.clone(),
        boot_id,
        socket_path,
        scrollback_dir,
        plan.cwd.clone(),
    );
    spec.argv = plan.argv.clone();
    spec.env = plan.env.clone();
    spec.cols = plan.cols;
    spec.rows = plan.rows;
    spec.binary = holder_bin.map(Path::to_owned);

    let handle = spawn_detached_holder(spec)?;
    Ok((plan, handle))
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Replaces `scrollback_dir`'s `a.log`/`b.log` from `staging_dir`, backing up
/// the originals on the same filesystem first and restoring them if any rename
/// fails.
fn swap_staged_segments(
    scrollback_dir: &Path,
    staging_dir: &Path,
    backup_dir: &Path,
) -> Result<()> {
    sheprd_daemon::paths::ensure_private_dir(backup_dir)?;

    let mut backed_up: Vec<&'static str> = Vec::new();
    for name in SEGMENT_NAMES {
        let target = scrollback_dir.join(name);
        if target.exists() {
            if let Err(error) = fs::rename(&target, backup_dir.join(name)) {
                restore_backup(scrollback_dir, backup_dir, &backed_up);
                return Err(error.into());
            }
            backed_up.push(name);
        }
    }

    let mut installed: Vec<&'static str> = Vec::new();
    for name in SEGMENT_NAMES {
        let staged = staging_dir.join(name);
        if staged.exists() {
            if let Err(error) = fs::rename(&staged, scrollback_dir.join(name)) {
                for placed in &installed {
                    let _ = remove_if_exists(&scrollback_dir.join(placed));
                }
                restore_backup(scrollback_dir, backup_dir, &backed_up);
                return Err(error.into());
            }
            installed.push(name);
        }
    }

    Ok(())
}

fn restore_backup(scrollback_dir: &Path, backup_dir: &Path, names: &[&str]) {
    for name in names {
        let _ = fs::rename(backup_dir.join(name), scrollback_dir.join(name));
    }
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn is_valid_resume(cmd: &ResumeCommand) -> bool {
    is_valid_argv(&cmd.argv)
        && cmd
            .cwd
            .as_deref()
            .is_none_or(|cwd| !cwd.chars().any(char::is_control))
}

fn is_valid_argv(argv: &[String]) -> bool {
    argv.first().is_some_and(|first| !first.is_empty())
        && argv.iter().all(|arg| !arg.chars().any(char::is_control))
}

fn strip_control(input: &str) -> String {
    input.chars().filter(|ch| !ch.is_control()).collect()
}
