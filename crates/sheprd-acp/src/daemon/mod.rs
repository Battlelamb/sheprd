//! Native `sheprd-acp daemon` host server, detached holder/worker supervision,
//! boot revival, and user service management.

pub(crate) mod chat;
mod error;
pub(crate) mod events;
pub(crate) mod lock;
mod pending;
pub(crate) mod pty;
pub(crate) mod recovery_queue;
pub(crate) mod revival;
pub(crate) mod rpc;
mod rpc_chat;
pub(crate) mod server;
pub(crate) mod service;
pub(crate) mod shell_init;
mod supervisor;

use std::{path::PathBuf, sync::Arc};

use sheprd_daemon::{boot::current_boot_id, paths::DaemonPaths};

pub use error::{Error, Result};

/// Parsed subcommand for `sheprd-acp daemon ...`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Serve {
        state_dir: Option<PathBuf>,
        auto_continue_on_reboot: bool,
    },
    Status {
        json: bool,
        state_dir: Option<PathBuf>,
    },
    Stop {
        state_dir: Option<PathBuf>,
    },
    InstallService,
    UninstallService,
    ShellInit(shell_init::ShellKind),
}

/// Executes a `sheprd-acp daemon` CLI command.
pub(crate) fn run(command: Command) -> anyhow::Result<()> {
    match command {
        Command::Serve {
            state_dir,
            auto_continue_on_reboot,
        } => {
            let paths = resolve_paths(state_dir)?;
            let boot_id = current_boot_id().map_err(Error::Core)?;
            let revival = revival::RevivalConfig {
                auto_continue_on_reboot,
                ..revival::RevivalConfig::default()
            };
            let handle = server::DaemonHandle::start(server::DaemonConfig {
                paths,
                boot_id,
                pty_launcher: Arc::new(pty::ProcessPtyLauncher),
                chat_launcher: Arc::new(chat::ProcessChatLauncher),
                revival,
                in_process: false,
            })?;
            handle.wait_until_stopped();
            Ok(())
        }
        Command::Status { json, state_dir } => {
            let paths = resolve_paths(state_dir)?;
            service::print_status(&paths, json)?;
            Ok(())
        }
        Command::Stop { state_dir } => {
            let paths = resolve_paths(state_dir)?;
            service::stop_daemon(&paths)?;
            Ok(())
        }
        Command::InstallService => {
            service::install_service()?;
            Ok(())
        }
        Command::UninstallService => {
            service::uninstall_service()?;
            Ok(())
        }
        Command::ShellInit(shell) => {
            print!("{}", shell_init::render(shell));
            Ok(())
        }
    }
}

pub(crate) fn resolve_paths(state_dir: Option<PathBuf>) -> Result<DaemonPaths> {
    match state_dir {
        Some(dir) => Ok(DaemonPaths::from_root(dir)),
        None => Ok(DaemonPaths::discover()?),
    }
}

/// Ensures the daemon is running for `paths` (used by `multiplex` v3).
pub(crate) fn ensure_running(paths: &DaemonPaths) -> Result<()> {
    service::ensure_running(paths)
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
