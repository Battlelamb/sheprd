#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{
    BrokerSnapshot, MenuAction, MenuEntry, build_menu, format_bytes, format_status_title,
    format_vm_label, http_mcp_config, stdio_mcp_config,
};
use sheprd_machine_broker_client::protocol::{
    CapacityInfo, GuestOs, ImageInfo, LeaseRole, LeaseSummary, MachineInfo, MachineState, Owner,
    OwnerKind,
};

fn sample_machine(name: &str, state: MachineState, driver: Option<LeaseSummary>) -> MachineInfo {
    MachineInfo {
        name: name.into(),
        guest_os: GuestOs::Macos,
        state,
        saved: false,
        ready: true,
        disk_bytes: 20 * 1024 * 1024 * 1024,
        driver,
        watchers: 0,
        disposable: false,
        source_image: None,
    }
}

#[test]
fn status_title_reflects_slots_external_vms_and_human_attention() {
    let offline = BrokerSnapshot::default();
    assert_eq!(format_status_title(&offline), "VM offline");

    let mut snap = BrokerSnapshot {
        connected: true,
        capacity: Some(CapacityInfo {
            in_use: 1,
            other_vms: 0,
            available: 1,
            limit: 2,
        }),
        ..BrokerSnapshot::default()
    };
    assert_eq!(format_status_title(&snap), "VM 1/2");

    snap.capacity = Some(CapacityInfo {
        in_use: 1,
        other_vms: 1,
        available: 0,
        limit: 2,
    });
    assert_eq!(format_status_title(&snap), "VM 2/2 (+1 ext)");

    snap.machines.push(sample_machine(
        "macos-15",
        MachineState::Running,
        Some(LeaseSummary {
            owner: Owner::new("claude", "Claude Desktop", OwnerKind::Agent).unwrap(),
            role: LeaseRole::Driver,
            disposable: false,
            source_image: None,
            expires_in_seconds: 55,
            paused_for_human: Some("Sign in to Apple Account".into()),
        }),
    ));
    assert_eq!(format_status_title(&snap), "VM 2/2 !");
}

#[test]
fn build_menu_includes_host_safety_banner_take_over_and_kill_switch() {
    let snap = BrokerSnapshot {
        connected: true,
        embedded_broker: true,
        socket_display: "/tmp/broker.sock".into(),
        broker_bin_path: "/usr/local/bin/sheprd-machine-broker".into(),
        machines: vec![sample_machine(
            "dev-mac",
            MachineState::Running,
            Some(LeaseSummary {
                owner: Owner::new("cursor", "Cursor", OwnerKind::Agent).unwrap(),
                role: LeaseRole::Driver,
                disposable: false,
                source_image: None,
                expires_in_seconds: 40,
                paused_for_human: Some("Approve 2FA".into()),
            }),
        )],
        images: vec![ImageInfo {
            name: "macos-base".into(),
            guest_os: GuestOs::Macos,
            disk_bytes: 15 * 1024 * 1024 * 1024,
        }],
        capacity: Some(CapacityInfo {
            in_use: 1,
            other_vms: 0,
            available: 1,
            limit: 2,
        }),
        mcp_http_url: Some("http://127.0.0.1:7475/mcp".into()),
        mcp_http_sessions: 1,
        active_tokens: 2,
        ..BrokerSnapshot::default()
    };

    let entries = build_menu(&snap);
    assert!(entries.iter().any(|entry| matches!(
        entry,
        MenuEntry::Header(text) if text.contains("Host control: impossible")
    )));
    assert!(entries.iter().any(|entry| matches!(
        entry,
        MenuEntry::Action {
            action: MenuAction::TakeOverVm(name),
            ..
        } if name == "dev-mac"
    )));
    assert!(entries.iter().any(|entry| matches!(
        entry,
        MenuEntry::Action {
            action: MenuAction::EmergencyDisconnect,
            ..
        }
    )));
    assert!(format_vm_label(&snap.machines[0]).contains("Needs Human"));
    assert_eq!(format_bytes(20 * 1024 * 1024 * 1024), "20.0 GiB");
}

fn view_item(snapshot: &BrokerSnapshot, machine: &str) -> Option<(String, bool)> {
    build_menu(snapshot)
        .into_iter()
        .find_map(|entry| match entry {
            MenuEntry::Submenu { items, .. } => items.into_iter().find_map(|item| match item {
                MenuEntry::Action {
                    title,
                    action: MenuAction::ViewVm(name),
                    enabled,
                } if name == machine => Some((title, enabled)),
                _ => None,
            }),
            _ => None,
        })
}

#[test]
fn vm_submenu_offers_view_and_says_when_input_is_allowed() {
    let mut snap = BrokerSnapshot {
        connected: true,
        machines: vec![
            sample_machine("live", MachineState::Running, None),
            sample_machine("off", MachineState::Stopped, None),
        ],
        ..BrokerSnapshot::default()
    };
    assert_eq!(
        view_item(&snap, "live"),
        Some(("View Screen…".to_owned(), true))
    );
    // Nothing to show while it is off.
    assert_eq!(
        view_item(&snap, "off"),
        Some(("View Screen…".to_owned(), false))
    );

    snap.human_leases.insert("live".into());
    assert_eq!(
        view_item(&snap, "live"),
        Some(("View and Control Screen…".to_owned(), true))
    );
}

#[test]
fn mcp_config_snippets_are_valid_json() {
    let stdio = stdio_mcp_config("/usr/local/bin/sheprd-machine-broker", Some("/tmp/b.sock"));
    let parsed: serde_json::Value = serde_json::from_str(&stdio).unwrap();
    assert_eq!(
        parsed["mcpServers"]["sheprd-vm"]["command"],
        "/usr/local/bin/sheprd-machine-broker"
    );
    assert_eq!(parsed["mcpServers"]["sheprd-vm"]["args"][0], "mcp");

    let http = http_mcp_config("http://127.0.0.1:7475/mcp", "shvm_secret");
    let parsed: serde_json::Value = serde_json::from_str(&http).unwrap();
    assert_eq!(
        parsed["mcpServers"]["sheprd-vm"]["headers"]["Authorization"],
        "Bearer shvm_secret"
    );
}

fn new_machine_entries(snapshot: &BrokerSnapshot) -> Vec<MenuEntry> {
    let menu = build_menu(snapshot);
    let golden = menu
        .iter()
        .position(
            |entry| matches!(entry, MenuEntry::Submenu { title, .. } if title.starts_with("MCP")),
        )
        .unwrap();
    let start = menu
        .iter()
        .position(|entry| match entry {
            MenuEntry::Submenu { title, .. } => title == "New Machine",
            MenuEntry::Header(text) => {
                text.starts_with("Making ") || text.starts_with("Could not make ")
            }
            _ => false,
        })
        .expect("new machine entries");
    menu[start..golden]
        .iter()
        .take_while(|entry| !matches!(entry, MenuEntry::Separator))
        .cloned()
        .collect()
}

#[test]
fn new_machine_submenu_offers_ubuntu_and_macos_only_when_sheprd_is_found() {
    use sheprd_machine_broker_client::protocol::{InstallInfo, InstallPhase};
    let mut snapshot = BrokerSnapshot {
        connected: true,
        can_make_macos: true,
        ..BrokerSnapshot::default()
    };
    let entries = new_machine_entries(&snapshot);
    let [MenuEntry::Submenu { items, .. }] = entries.as_slice() else {
        panic!("expected one New Machine submenu");
    };
    let actions: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            MenuEntry::Action { title, action, .. } => Some((title.as_str(), action.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        actions,
        vec![
            ("Ubuntu (Wayland)…", MenuAction::CreateLinuxVm(None)),
            ("macOS…", MenuAction::NewMacosVm),
        ]
    );
    snapshot.can_make_macos = false;
    let entries = new_machine_entries(&snapshot);
    let [MenuEntry::Submenu { items, .. }] = entries.as_slice() else {
        panic!("expected one New Machine submenu");
    };
    assert_eq!(items.len(), 1);

    // While one is made, its progress and Stop replace the submenu.
    snapshot.install = Some(InstallInfo {
        machine: "ubuntu-2".into(),
        image: "ubuntu-wayland".into(),
        phase: InstallPhase::Downloading {
            done_bytes: 312_000_000,
            total_bytes: 612_000_000,
        },
    });
    let entries = new_machine_entries(&snapshot);
    assert_eq!(
        entries[0],
        MenuEntry::Header("Making ubuntu-2 — downloading 312 of 612 MB".into())
    );
    assert!(matches!(
        &entries[1],
        MenuEntry::Action { title, action: MenuAction::CancelInstall, enabled: true }
            if title == "Stop Making ubuntu-2"
    ));

    // A failure says why and offers to try the same name again or dismiss.
    snapshot.install = snapshot.install.take().map(|install| InstallInfo {
        phase: InstallPhase::Failed {
            message: "Stopped".into(),
        },
        ..install
    });
    let entries = new_machine_entries(&snapshot);
    assert_eq!(
        entries[0],
        MenuEntry::Header("Could not make ubuntu-2: Stopped".into())
    );
    assert!(entries.iter().any(|entry| matches!(
        entry,
        MenuEntry::Action { action: MenuAction::CreateLinuxVm(Some(name)), .. } if name == "ubuntu-2"
    )));
    assert!(entries.iter().any(|entry| matches!(
        entry,
        MenuEntry::Action {
            action: MenuAction::CancelInstall,
            ..
        }
    )));
}
