//! Native PTY hosting, detached `sheprd-acp pty-holder` processes, streaming
//! OSC metadata extraction, and eager post-reboot shell revival.

pub(crate) mod client;
mod error;
pub(crate) mod holder;
pub(crate) mod host;
pub(crate) mod input_queue;
pub(crate) mod osc;
pub(crate) mod revive;
#[cfg(unix)]
pub(crate) mod unix;
pub(crate) mod windows;

use std::{ffi::OsString, path::PathBuf, process::ExitCode};

use sheprd_daemon::{boot::BootId, paths::DaemonPaths, protocol::TerminalId};

pub(crate) use error::{Error, Result};

/// CLI subcommand launching a detached PTY holder process.
pub(crate) const HOLDER_SUBCOMMAND: &str = "pty-holder";
/// Internal Unix exec shim creating a fresh session + controlling terminal
/// without `unsafe`.
pub(crate) const EXEC_SUBCOMMAND: &str = "pty-exec";

/// Parsed CLI options for `sheprd-acp pty-holder`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HolderOptions {
    pub announce_ready: bool,
    pub argv: Vec<String>,
    pub boot_id: Option<BootId>,
    pub cols: u16,
    pub cwd: Option<PathBuf>,
    pub detach: bool,
    pub env: Vec<(String, String)>,
    pub restore_banner: Option<String>,
    pub rows: u16,
    pub scrollback_dir: Option<PathBuf>,
    pub socket_path: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub terminal_id: TerminalId,
}

/// Runs `sheprd-acp pty-holder` with the resolved paths and boot ID.
pub(crate) fn run_holder(options: HolderOptions) -> Result<()> {
    let paths = match options.state_dir {
        Some(root) => DaemonPaths::from_root(root),
        None => DaemonPaths::discover()?,
    };
    let socket_path = match options.socket_path {
        Some(path) => path,
        None => {
            paths.ensure_layout()?;
            paths.pty_socket_path(&options.terminal_id)?
        }
    };
    let scrollback_dir = match options.scrollback_dir {
        Some(dir) => dir,
        None => {
            paths.ensure_layout()?;
            paths.scrollback_dir(&options.terminal_id)?
        }
    };
    let boot_id = match options.boot_id {
        Some(id) => id,
        None => sheprd_daemon::boot::current_boot_id()?,
    };
    let cwd = match options.cwd {
        Some(dir) => dir,
        None => std::env::current_dir()?,
    };
    let session_helper = std::env::current_exe().ok();

    holder::run(holder::HolderConfig {
        announce_ready: options.announce_ready,
        argv: options.argv,
        boot_id,
        cols: options.cols,
        cwd,
        detach: options.detach,
        env: options.env,
        restore_banner: options.restore_banner,
        rows: options.rows,
        scrollback_dir,
        session_helper,
        socket_path,
        terminal_id: options.terminal_id,
    })
}

/// Runs the internal `sheprd-acp pty-exec -- PROGRAM [ARGS...]` session-leader
/// shim on Unix.
pub(crate) fn run_exec(program: &OsString, args: &[OsString]) -> ExitCode {
    #[cfg(unix)]
    {
        unix::exec_in_session(program, args)
    }
    #[cfg(not(unix))]
    {
        let _ = (program, args);
        eprintln!("sheprd-acp: pty-exec is only supported on Unix");
        ExitCode::FAILURE
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
