//! Pure cross-platform view model for the macOS VM menu bar app.
//!
//! Converts broker snapshots, active HTTP MCP state, token counts, and audit
//! entries into a status bar title, a structured menu tree, and copyable MCP
//! client configuration snippets.

mod install;

use serde_json::json;
use sheprd_machine_broker_client::protocol::{
    AuditEntry, CapacityInfo, ImageInfo, InstallInfo, MachineInfo, MachineState, OwnerKind,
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
    /// Whether Sheprd.app is found, which makes macOS machines itself.
    pub can_make_macos: bool,
    pub audit: Vec<AuditEntry>,
    pub mcp_http_url: Option<String>,
    pub mcp_http_sessions: usize,
    pub active_tokens: usize,
    /// Machine names currently held by this menu bar's own Human Take Over lease.
    pub human_leases: BTreeSet<String>,
    /// Transient feedback banner from the most recent user action.
    pub notice: Option<String>,
    /// Error message when broker connectivity or an action failed.
    pub last_error: Option<String>,
}

/// Interactive action triggered from a menu item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuAction {
    StartVm(String),
    /// Opens the window showing a VM's screen (and taking input while held).
    ViewVm(String),
    StopVm {
        name: String,
        force: bool,
    },
    SuspendVm(String),
    TakeOverVm(String),
    ReleaseHumanLease(String),
    LaunchDisposableClone(String),
    /// Make an Ubuntu (Wayland) machine, named or with a free name.
    CreateLinuxVm(Option<String>),
    /// Stop the install under way, or dismiss a failed one.
    CancelInstall,
    /// Ask Sheprd.app to make a macOS machine, which only it can install.
    NewMacosVm,
    ToggleHttpMcp,
    CreateAndCopyBearerToken,
    CopyStdioMcpConfig,
    CopyHttpMcpConfig,
    RevokeAllTokens,
    EmergencyDisconnect,
    RefreshNow,
    Quit,
}

/// One node in the platform-independent menu tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Header(String),
    Separator,
    Action {
        title: String,
        action: MenuAction,
        enabled: bool,
    },
    Submenu {
        title: String,
        items: Vec<MenuEntry>,
    },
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

/// Builds the full menu tree from `snapshot`.
pub fn build_menu(snapshot: &BrokerSnapshot) -> Vec<MenuEntry> {
    let mut entries = Vec::new();

    // 1. Header & structural host safety banner.
    if snapshot.connected {
        let mode = if snapshot.embedded_broker {
            "embedded broker"
        } else {
            "shared broker"
        };
        if let Some(cap) = &snapshot.capacity {
            let used = cap.in_use.saturating_add(cap.other_vms);
            entries.push(MenuEntry::Header(format!(
                "Sheprd VM ({mode}) — {used}/{} slots ({} ext, {} free)",
                cap.limit, cap.other_vms, cap.available
            )));
        } else {
            entries.push(MenuEntry::Header(format!("Sheprd VM ({mode})")));
        }
    } else {
        entries.push(MenuEntry::Header("Sheprd VM — Broker offline".to_owned()));
    }
    entries.push(MenuEntry::Header(
        "Host control: impossible (VM-only, no host permissions)".to_owned(),
    ));

    if let Some(notice) = &snapshot.notice {
        entries.push(MenuEntry::Header(format!("Status: {notice}")));
    }
    if let Some(error) = &snapshot.last_error {
        entries.push(MenuEntry::Header(format!("Error: {error}")));
    }

    // 2. Attention items for any VM waiting on human intervention.
    let paused: Vec<(&str, &str)> = snapshot
        .machines
        .iter()
        .filter_map(|machine| {
            let reason = machine
                .driver
                .as_ref()
                .and_then(|lease| lease.paused_for_human.as_deref())?;
            Some((machine.name.as_str(), reason))
        })
        .collect();
    if !paused.is_empty() {
        entries.push(MenuEntry::Separator);
        for (name, reason) in paused {
            entries.push(MenuEntry::Action {
                title: format!("Needs human: {name} — {reason} (Click to Take Over)"),
                action: MenuAction::TakeOverVm(name.to_owned()),
                enabled: true,
            });
        }
    }

    // 3. Virtual machines list.
    entries.push(MenuEntry::Separator);
    if !snapshot.connected {
        entries.push(MenuEntry::Header(format!(
            "Socket: {}",
            snapshot.socket_display
        )));
    } else if snapshot.machines.is_empty() {
        entries.push(MenuEntry::Header(
            "No virtual machines installed".to_owned(),
        ));
    } else {
        for machine in &snapshot.machines {
            entries.push(build_vm_submenu(machine, &snapshot.human_leases));
        }
    }

    if snapshot.connected {
        entries.extend(install::entries(
            snapshot.install.as_ref(),
            snapshot.can_make_macos,
        ));
    }

    // 4. Golden images (launch disposable CoW clones).
    if snapshot.connected && !snapshot.images.is_empty() {
        entries.push(MenuEntry::Separator);
        let items = snapshot
            .images
            .iter()
            .map(|image| MenuEntry::Action {
                title: format!(
                    "Launch disposable clone from {} ({})",
                    image.name,
                    format_bytes(image.disk_bytes)
                ),
                action: MenuAction::LaunchDisposableClone(image.name.clone()),
                enabled: snapshot
                    .capacity
                    .as_ref()
                    .is_none_or(|cap| cap.available > 0),
            })
            .collect();
        entries.push(MenuEntry::Submenu {
            title: format!("Golden Images ({})", snapshot.images.len()),
            items,
        });
    }

    // 5. MCP server controls & client setup snippets.
    entries.push(MenuEntry::Separator);
    let mcp_status = match &snapshot.mcp_http_url {
        Some(url) => format!(
            "MCP HTTP: {url} ({}, {})",
            plural(snapshot.mcp_http_sessions, "session", "sessions"),
            plural(snapshot.active_tokens, "token", "tokens"),
        ),
        None => format!(
            "MCP HTTP: Off ({})",
            plural(snapshot.active_tokens, "active token", "active tokens")
        ),
    };
    let mut mcp_items = vec![
        MenuEntry::Header(mcp_status),
        MenuEntry::Action {
            title: if snapshot.mcp_http_url.is_some() {
                "Stop HTTP MCP Server".to_owned()
            } else {
                "Start HTTP MCP Server (127.0.0.1)".to_owned()
            },
            action: MenuAction::ToggleHttpMcp,
            enabled: snapshot.embedded_broker,
        },
        MenuEntry::Separator,
        MenuEntry::Action {
            title: "Copy Stdio MCP Config (Claude / Cursor / Moltis)".to_owned(),
            action: MenuAction::CopyStdioMcpConfig,
            enabled: true,
        },
        MenuEntry::Action {
            title: "Create Token & Copy HTTP MCP Config".to_owned(),
            action: MenuAction::CopyHttpMcpConfig,
            enabled: true,
        },
        MenuEntry::Action {
            title: "Create & Copy Bearer Token".to_owned(),
            action: MenuAction::CreateAndCopyBearerToken,
            enabled: true,
        },
        MenuEntry::Separator,
        MenuEntry::Action {
            title: format!("Revoke All Tokens ({})", snapshot.active_tokens),
            action: MenuAction::RevokeAllTokens,
            enabled: snapshot.active_tokens > 0,
        },
    ];
    if !snapshot.embedded_broker {
        mcp_items.insert(
            2,
            MenuEntry::Header("HTTP toggle available when running embedded broker".to_owned()),
        );
    }
    entries.push(MenuEntry::Submenu {
        title: "MCP Server & Tokens".to_owned(),
        items: mcp_items,
    });

    // 6. Recent audit log submenu.
    let audit_items = if snapshot.audit.is_empty() {
        vec![MenuEntry::Header("No audit entries yet".to_owned())]
    } else {
        snapshot
            .audit
            .iter()
            .rev()
            .take(15)
            .map(|entry| MenuEntry::Header(format_audit_line(entry)))
            .collect()
    };
    entries.push(MenuEntry::Submenu {
        title: format!("Audit Log ({})", snapshot.audit.len()),
        items: audit_items,
    });

    // 7. Emergency Disconnect kill switch & app controls.
    entries.push(MenuEntry::Separator);
    let active_agents = snapshot
        .machines
        .iter()
        .filter(|machine| {
            machine
                .driver
                .as_ref()
                .is_some_and(|lease| lease.owner.kind != OwnerKind::Human)
        })
        .count();
    let kill_title = if active_agents > 0 || snapshot.mcp_http_sessions > 0 {
        format!(
            "Emergency Disconnect ({}, {})",
            plural(active_agents, "agent lease", "agent leases"),
            plural(snapshot.mcp_http_sessions, "HTTP session", "HTTP sessions"),
        )
    } else {
        "Emergency Disconnect (Preempt Agents & Revoke Tokens)".to_owned()
    };
    entries.push(MenuEntry::Action {
        title: kill_title,
        action: MenuAction::EmergencyDisconnect,
        enabled: true,
    });

    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::Action {
        title: "Refresh Now".to_owned(),
        action: MenuAction::RefreshNow,
        enabled: true,
    });
    entries.push(MenuEntry::Action {
        title: "Quit Sheprd VM Menu Bar".to_owned(),
        action: MenuAction::Quit,
        enabled: true,
    });

    entries
}

fn build_vm_submenu(machine: &MachineInfo, human_leases: &BTreeSet<String>) -> MenuEntry {
    let is_live = machine.state.is_live();
    let has_human_lease = human_leases.contains(&machine.name);
    let has_agent_driver = machine
        .driver
        .as_ref()
        .is_some_and(|lease| lease.owner.kind != OwnerKind::Human);

    let mut items = vec![MenuEntry::Header(format!(
        "{} · {} · {}{}",
        format_guest_os(machine.guest_os),
        format_bytes(machine.disk_bytes),
        plural(machine.watchers as usize, "watcher", "watchers"),
        if machine.disposable {
            " · disposable"
        } else {
            ""
        }
    ))];

    if let Some(driver) = &machine.driver {
        items.push(MenuEntry::Header(format!(
            "Driver: {} ({:?}, {}s left)",
            driver.owner.label, driver.owner.kind, driver.expires_in_seconds
        )));
        if let Some(reason) = &driver.paused_for_human {
            items.push(MenuEntry::Header(format!("Paused for human: {reason}")));
        }
    } else {
        items.push(MenuEntry::Header("Driver: none (free)".to_owned()));
    }

    items.push(MenuEntry::Separator);
    items.push(MenuEntry::Action {
        title: if has_human_lease {
            "View and Control Screen…".to_owned()
        } else {
            "View Screen…".to_owned()
        },
        action: MenuAction::ViewVm(machine.name.clone()),
        enabled: is_live,
    });

    if has_agent_driver {
        items.push(MenuEntry::Action {
            title: "Take Over (Preempt Agent)".to_owned(),
            action: MenuAction::TakeOverVm(machine.name.clone()),
            enabled: true,
        });
    } else if has_human_lease {
        items.push(MenuEntry::Action {
            title: "Release Human Lease".to_owned(),
            action: MenuAction::ReleaseHumanLease(machine.name.clone()),
            enabled: true,
        });
    } else {
        items.push(MenuEntry::Action {
            title: "Claim for Human Control".to_owned(),
            action: MenuAction::TakeOverVm(machine.name.clone()),
            enabled: true,
        });
    }

    items.push(MenuEntry::Separator);
    items.push(MenuEntry::Action {
        title: if machine.saved {
            "Resume VM".to_owned()
        } else {
            "Start VM".to_owned()
        },
        action: MenuAction::StartVm(machine.name.clone()),
        enabled: !is_live,
    });
    items.push(MenuEntry::Action {
        title: "Suspend VM (Save State)".to_owned(),
        action: MenuAction::SuspendVm(machine.name.clone()),
        enabled: matches!(machine.state, MachineState::Running),
    });
    items.push(MenuEntry::Action {
        title: "Stop VM".to_owned(),
        action: MenuAction::StopVm {
            name: machine.name.clone(),
            force: false,
        },
        enabled: is_live,
    });
    items.push(MenuEntry::Action {
        title: "Force Power Off".to_owned(),
        action: MenuAction::StopVm {
            name: machine.name.clone(),
            force: true,
        },
        enabled: is_live,
    });

    MenuEntry::Submenu {
        title: format_vm_label(machine),
        items,
    }
}

/// Formats a compact one-line VM summary for the top-level menu.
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
            format!(" · Needs Human ({})", lease.owner.label)
        }
        Some(lease) => format!(" · {}", lease.owner.label),
        None => String::new(),
    };
    format!("{glyph} {} [{state}{driver}]", machine.name)
}

/// Formats one broker audit entry for the menu bar audit submenu.
pub fn format_audit_line(entry: &AuditEntry) -> String {
    let machine = entry.machine.as_deref().unwrap_or("-");
    let owner = entry
        .owner
        .as_ref()
        .map(|owner| owner.label.as_str())
        .unwrap_or("-");
    format!(
        "#{} {} ({machine}) by {owner}: {}",
        entry.seq, entry.action, entry.outcome
    )
}

/// Formats a guest OS label for menu headers.
fn format_guest_os(os: sheprd_machine_broker_client::protocol::GuestOs) -> &'static str {
    use sheprd_machine_broker_client::protocol::GuestOs;
    match os {
        GuestOs::Macos => "macOS",
        GuestOs::Linux => "Linux",
        GuestOs::Windows => "Windows",
        GuestOs::Custom => "Custom",
    }
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("{count} {singular}")
    } else {
        format!("{count} {plural}")
    }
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
