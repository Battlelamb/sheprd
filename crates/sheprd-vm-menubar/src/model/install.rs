//! The New Machine submenu, and in its place the install under way.

use super::{MenuAction, MenuEntry};
use sheprd_machine_broker_client::protocol::{InstallInfo, InstallPhase};

/// Entries for making a machine: a New Machine submenu, or while the broker
/// makes one, its progress and a way to stop it, or why it failed.
pub(super) fn entries(install: Option<&InstallInfo>, can_make_macos: bool) -> Vec<MenuEntry> {
    let Some(install) = install else {
        let mut items = vec![MenuEntry::Action {
            title: "Ubuntu (Wayland)…".to_owned(),
            action: MenuAction::CreateLinuxVm(None),
            enabled: true,
        }];
        if can_make_macos {
            items.push(MenuEntry::Action {
                title: "macOS…".to_owned(),
                action: MenuAction::NewMacosVm,
                enabled: true,
            });
        }
        return vec![MenuEntry::Submenu {
            title: "New Machine".to_owned(),
            items,
        }];
    };
    let name = &install.machine;
    match &install.phase {
        InstallPhase::Failed { message } => vec![
            MenuEntry::Header(format!("Could not make {name}: {message}")),
            MenuEntry::Action {
                title: format!("Try Making {name} Again"),
                action: MenuAction::CreateLinuxVm(Some(name.clone())),
                enabled: true,
            },
            MenuEntry::Action {
                title: "Dismiss".to_owned(),
                action: MenuAction::CancelInstall,
                enabled: true,
            },
        ],
        phase => vec![
            MenuEntry::Header(format!("Making {name} — {}", progress(phase))),
            MenuEntry::Action {
                title: format!("Stop Making {name}"),
                action: MenuAction::CancelInstall,
                enabled: true,
            },
        ],
    }
}

fn progress(phase: &InstallPhase) -> String {
    match phase {
        InstallPhase::Downloading {
            done_bytes,
            total_bytes: 0,
        } => format!("downloading, {} MB so far", megabytes(*done_bytes)),
        InstallPhase::Downloading {
            done_bytes,
            total_bytes,
        } => format!(
            "downloading {} of {} MB",
            megabytes(*done_bytes),
            megabytes(*total_bytes)
        ),
        InstallPhase::Verifying => "verifying…".to_owned(),
        InstallPhase::Preparing => "preparing…".to_owned(),
        InstallPhase::Failed { message } => message.clone(),
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes / 1_000_000
}
