//! Pure cross-platform view model for the macOS VM menu bar app.
//!
//! Turns broker snapshots into a status bar title, says which actions there
//! are, and writes the MCP client configuration people copy.

pub mod install;

use crate::{
    activity::BUTTON_OWNER,
    prefs::{Pref, Prefs},
};
use serde_json::json;
use sheprd_machine_broker::TokenSummary;
use sheprd_machine_broker_client::protocol::{
    AuditEntry, BrokerSettings, CapacityInfo, ImageInfo, InstallInfo, MachineInfo, MachineState,
    OwnerKind, SettingsChange,
};
use std::collections::BTreeSet;

/// Snapshot of broker, MCP, and token state rendered by the menu bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrokerSnapshot {
    pub connected: bool,
    pub embedded_broker: bool,
    pub socket_display: String,
    pub broker_bin_path: String,
    pub machines: Vec<MachineInfo>,
    pub images: Vec<ImageInfo>,
    pub capacity: Option<CapacityInfo>,
    /// The machine the broker is making, or the last one that failed.
    pub install: Option<InstallInfo>,
    pub audit: Vec<AuditEntry>,
    pub mcp_http_url: Option<String>,
    pub mcp_http_sessions: usize,
    pub active_tokens: usize,
    /// The access keys, those taken back included.
    pub tokens: Vec<TokenSummary>,
    /// Machine names currently held by this menu bar's own Human Take Over lease.
    pub human_leases: BTreeSet<String>,
    /// What the person decided for every client. `None` from a broker too old
    /// to keep any.
    pub settings: Option<BrokerSettings>,
    /// Why the broker could not read them; agents get the strictest rules.
    pub settings_problem: Option<String>,
    /// Whether the running broker is a service this app can restart.
    pub broker_service: bool,
    pub prefs: Prefs,
    /// Whether the app opens at login; `None` where it cannot.
    pub opens_at_login: Option<bool>,
    /// Transient feedback banner from the most recent user action.
    pub notice: Option<String>,
    /// Error message when broker connectivity or an action failed.
    pub last_error: Option<String>,
}

/// Something the person asks for, which the worker does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    StartVm(String),
    StopVm {
        name: String,
        force: bool,
    },
    SuspendVm(String),
    TakeOverVm(String),
    ReleaseHumanLease(String),
    /// Ends the person's lease and returns the VM to the agent waiting for it.
    HandBackVm(String),
    /// Make a machine from an image and start it if there is room. A machine
    /// that is not kept is deleted when the person stops driving it.
    CreateVm {
        image: String,
        name: String,
        keep: bool,
    },
    DeleteVm(String),
    RenameVm {
        name: String,
        new_name: String,
    },
    /// Make a temporary machine permanent.
    KeepVm(String),
    /// Copy a stopped machine.
    DuplicateVm {
        name: String,
        new_name: String,
    },
    /// Save a stopped machine as an image.
    SaveImage {
        machine: String,
        image: String,
    },
    DeleteImage(String),
    RenameImage {
        image: String,
        new_name: String,
    },
    /// Download macOS, or Ubuntu, and make a machine with it.
    InstallMachine {
        macos: bool,
        name: String,
    },
    /// Stop the install under way, or dismiss a failed one.
    CancelInstall,
    CopyStdioMcpConfig,
    /// Create a key named after an agent, and copy what connects it.
    ConnectAgent(String),
    /// Take one key's access away, by its ID.
    RevokeKey(String),
    EmergencyDisconnect,
    /// Change one of the broker's settings.
    ChangeSetting(SettingsChange),
    /// Change one of the app's own.
    SetPref(Pref),
    OpenAtLogin(bool),
    /// Restart the background broker, which an update left running.
    RestartBroker,
    /// Quit, doing with running machines what the settings say.
    Quit,
    /// Quit, suspending the machines nobody else uses, or not.
    QuitWith {
        suspend: bool,
    },
}

impl MenuAction {
    /// Whether it still runs while quitting waits for a machine: what takes
    /// access away, or lets go. Nothing that starts work or lets anyone in.
    pub fn runs_while_quitting(&self) -> bool {
        matches!(
            self,
            Self::EmergencyDisconnect
                | Self::RevokeKey(_)
                | Self::SetPref(Pref::Connections(false))
                | Self::ReleaseHumanLease(_)
                | Self::HandBackVm(_)
                | Self::CancelInstall
        )
    }

    /// The existing machine it acts on.
    pub fn machine(&self) -> Option<&str> {
        match self {
            Self::StartVm(name)
            | Self::StopVm { name, .. }
            | Self::SuspendVm(name)
            | Self::TakeOverVm(name)
            | Self::ReleaseHumanLease(name)
            | Self::HandBackVm(name)
            | Self::DeleteVm(name)
            | Self::RenameVm { name, .. }
            | Self::KeepVm(name)
            | Self::DuplicateVm { name, .. }
            | Self::SaveImage { machine: name, .. } => Some(name),
            _ => None,
        }
    }

    /// What shows as busy while it runs: a machine, or the image or key it is
    /// about, marked so that they cannot meet a machine's name.
    pub fn subject(&self) -> String {
        match self {
            Self::CreateVm { name, .. } => name.clone(),
            Self::DeleteImage(image) | Self::RenameImage { image, .. } => format!("image/{image}"),
            Self::RevokeKey(id) => format!("key/{id}"),
            Self::ConnectAgent(_) => "connect/".to_owned(),
            Self::RestartBroker => "broker/".to_owned(),
            _ if self.is_setting() => "settings/".to_owned(),
            other => other.machine().unwrap_or_default().to_owned(),
        }
    }

    /// Whether it changes a setting, so that another one may follow before it
    /// is done.
    pub fn is_setting(&self) -> bool {
        matches!(
            self,
            Self::ChangeSetting(_) | Self::SetPref(_) | Self::OpenAtLogin(_)
        )
    }

    pub fn is_quit(&self) -> bool {
        matches!(self, Self::Quit | Self::QuitWith { .. })
    }

    /// The machine it makes or renames to, to open once it is done.
    pub fn makes(&self) -> Option<&str> {
        match self {
            Self::CreateVm { name, .. }
            | Self::RenameVm { new_name: name, .. }
            | Self::DuplicateVm { new_name: name, .. } => Some(name),
            _ => None,
        }
    }
}

impl BrokerSnapshot {
    /// Shows a changed setting before the broker or the disk has it.
    pub fn show(&mut self, action: &MenuAction) {
        match action {
            MenuAction::ChangeSetting(change) => {
                self.settings = self.settings.take().map(|now| now.changed(change.clone()));
            }
            MenuAction::SetPref(pref) => self.prefs = self.prefs.with(*pref),
            MenuAction::OpenAtLogin(on) => {
                self.opens_at_login = self.opens_at_login.map(|_| *on);
            }
            _ => {}
        }
    }

    /// Whether the broker is older than this app and lacks what it needs.
    pub fn outdated_broker(&self) -> bool {
        self.connected && self.settings.is_none()
    }

    /// The machines quitting would suspend: those that run and that nobody
    /// else uses. The agents of an embedded broker lose theirs with it.
    pub fn suspended_by_quitting(&self) -> Vec<String> {
        self.machines
            .iter()
            .filter(|machine| {
                matches!(
                    machine.state,
                    MachineState::Starting | MachineState::Running
                )
            })
            .filter(|machine| match &machine.driver {
                None => true,
                // One of this app's buttons is at work on it.
                Some(lease) if lease.owner.id == BUTTON_OWNER => true,
                Some(_) if self.human_leases.contains(&machine.name) => true,
                Some(lease) => self.embedded_broker && lease.owner.kind != OwnerKind::Human,
            })
            .map(|machine| machine.name.clone())
            .collect()
    }
}

/// Computes the compact menu bar status title shown next to the status icon.
pub fn format_status_title(snapshot: &BrokerSnapshot) -> String {
    if !snapshot.connected {
        return "VM offline".to_owned();
    }
    let needs_human = snapshot.machines.iter().any(|machine| {
        machine
            .driver
            .as_ref()
            .and_then(|lease| lease.paused_for_human.as_ref())
            .is_some()
    });
    let Some(cap) = &snapshot.capacity else {
        return if needs_human {
            "VM !".to_owned()
        } else {
            "VM".to_owned()
        };
    };
    let used = cap.in_use.saturating_add(cap.other_vms);
    if needs_human {
        format!("VM {used}/{} !", cap.limit)
    } else if cap.other_vms > 0 {
        format!("VM {used}/{} (+{} ext)", cap.limit, cap.other_vms)
    } else {
        format!("VM {used}/{}", cap.limit)
    }
}

/// Formats a compact one-line VM summary for `--status-once`.
pub fn format_vm_label(machine: &MachineInfo) -> String {
    let glyph = match machine.state {
        MachineState::Running => "●",
        MachineState::Starting | MachineState::Saving => "◐",
        MachineState::Stopped => "○",
        MachineState::Failed { .. } => "✕",
    };
    let state = match &machine.state {
        MachineState::Running => "Running",
        MachineState::Starting => "Starting",
        MachineState::Saving => "Saving",
        MachineState::Stopped if machine.saved => "Saved",
        MachineState::Stopped => "Stopped",
        MachineState::Failed { .. } => "Failed",
    };
    let driver = match &machine.driver {
        Some(lease) if lease.paused_for_human.is_some() => {
            format!(" · Needs Human ({})", lease.owner.display_name())
        }
        Some(lease) => format!(" · {}", lease.owner.display_name()),
        None => String::new(),
    };
    format!("{glyph} {} [{state}{driver}]", machine.name)
}

/// Formats disk size cleanly without floating-point edge cases.
pub fn format_bytes(bytes: u64) -> String {
    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else if bytes >= MIB {
        format!("{:.0} MiB", bytes as f64 / MIB as f64)
    } else {
        format!("{bytes} B")
    }
}

/// Generates a copy-pasteable stdio MCP client config snippet (Claude Desktop /
/// Cursor / Moltis).
pub fn stdio_mcp_config(broker_bin: &str, socket_path: Option<&str>) -> String {
    let mut args = vec!["mcp".to_owned()];
    if let Some(socket) = socket_path {
        args.push("--socket".to_owned());
        args.push(socket.to_owned());
    }
    let value = json!({
        "mcpServers": {
            "sheprd-vm": {
                "command": broker_bin,
                "args": args
            }
        }
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned())
}

/// Generates a copy-pasteable Streamable HTTP MCP client config snippet.
pub fn http_mcp_config(url: &str, bearer_token: &str) -> String {
    let value = json!({
        "mcpServers": {
            "sheprd-vm": {
                "type": "http",
                "url": url,
                "headers": {
                    "Authorization": format!("Bearer {bearer_token}")
                }
            }
        }
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned())
}

/// Formats a concise one-line CLI summary for `--status-once` / non-macOS usage.
pub fn format_cli_summary(snapshot: &BrokerSnapshot) -> String {
    let title = format_status_title(snapshot);
    let mut out = format!("{title}\nHost control: impossible (VM-only)\n");
    if let Some(url) = &snapshot.mcp_http_url {
        out.push_str(&format!(
            "MCP HTTP: {url} ({} session(s), {} token(s))\n",
            snapshot.mcp_http_sessions, snapshot.active_tokens
        ));
    }
    for machine in &snapshot.machines {
        out.push_str(&format!("  {}\n", format_vm_label(machine)));
    }
    out
}

#[cfg(test)]
mod tests;
