#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{
    BrokerSnapshot, MenuAction, format_bytes, format_status_title, format_vm_label,
    http_mcp_config, install, stdio_mcp_config,
};
use crate::prefs::Pref;
use sheprd_machine_broker_client::protocol::{
    BrokerSettings, CapacityInfo, GuestOs, InstallInfo, InstallPhase, LeaseRole, LeaseSummary,
    MachineInfo, MachineState, OnQuit, Owner, OwnerContext, OwnerKind, SettingsChange,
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
        parked: None,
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
fn a_machines_line_says_who_needs_the_person() {
    let owner = Owner::new("cursor", "Cursor", OwnerKind::Agent)
        .unwrap()
        .with_context(OwnerContext::new("forecast", Some("week-view".into())).ok());
    let machine = sample_machine(
        "dev-mac",
        MachineState::Running,
        Some(LeaseSummary {
            owner,
            role: LeaseRole::Driver,
            disposable: false,
            source_image: None,
            expires_in_seconds: 40,
            paused_for_human: Some("Approve 2FA".into()),
        }),
    );
    assert!(format_vm_label(&machine).contains("Needs Human (Cursor (forecast / week-view))"));
    assert_eq!(format_bytes(20 * 1024 * 1024 * 1024), "20.0 GiB");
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

fn making(phase: InstallPhase) -> InstallInfo {
    InstallInfo {
        machine: "mac".into(),
        image: "macos".into(),
        phase,
        percent: None,
    }
}

#[test]
fn an_installs_progress_reads_as_words_and_a_share() {
    let part = making(InstallPhase::Downloading {
        done_bytes: 312_000_000,
        total_bytes: 624_000_000,
    });
    assert_eq!(install::progress(&part), "downloading 312 of 624 MB");
    assert_eq!(install::share(&part), Some(0.5));
    let unknown = making(InstallPhase::Downloading {
        done_bytes: 5_000_000,
        total_bytes: 0,
    });
    assert_eq!(install::progress(&unknown), "downloading, 5 MB so far");
    assert_eq!(install::share(&unknown), None);
    let failed = making(InstallPhase::Failed {
        message: "Stopped".into(),
    });
    assert_eq!(install::progress(&failed), "Stopped");
}

#[test]
fn a_changed_setting_shows_before_the_broker_has_it() {
    let mut snapshot = BrokerSnapshot {
        settings: Some(BrokerSettings::default()),
        opens_at_login: None,
        ..BrokerSnapshot::default()
    };
    snapshot.show(&MenuAction::ChangeSetting(SettingsChange::OnQuit {
        value: OnQuit::Ask,
    }));
    assert_eq!(
        snapshot.settings.as_ref().map(|settings| settings.on_quit),
        Some(OnQuit::Ask)
    );
    snapshot.show(&MenuAction::SetPref(Pref::Shortcut(true)));
    assert!(snapshot.prefs.shortcut);
    // Where it cannot open at login, nothing pretends it does.
    snapshot.show(&MenuAction::OpenAtLogin(true));
    assert_eq!(snapshot.opens_at_login, None);
    // An older broker keeps no settings to show.
    snapshot.settings = None;
    snapshot.show(&MenuAction::ChangeSetting(SettingsChange::KeepSlot {
        kept: true,
    }));
    assert_eq!(snapshot.settings, None);
}
