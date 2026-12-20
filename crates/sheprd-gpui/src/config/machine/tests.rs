#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn lends_by_default_and_adds_hosts_once() {
    let config = MachineConfig::default();
    assert!(config.lend);
    let hosts = config.adding("mini-2").unwrap_or_default();
    assert_eq!(hosts, ["mini-2"]);
    let config = MachineConfig {
        borrow_from: hosts,
        ..MachineConfig::default()
    };
    assert!(config.borrows_from("mini-2"));
    assert!(config.adding("mini-2").is_none());
}

#[test]
fn reads_the_table() {
    let config: MachineConfig = toml::from_str(
        "lend = false\nborrow_from = [\"mini-1\"]\nvm_menubar = true\nmcp_broker = true",
    )
    .unwrap_or_default();
    assert!(!config.lend);
    assert!(config.borrows_from("mini-1"));
    assert!(config.vm_menubar);
    assert!(config.mcp_broker);
}

#[test]
fn external_mcp_and_menubar_default_off_and_persist() {
    let defaults = MachineConfig::default();
    assert!(!defaults.vm_menubar);
    assert!(!defaults.mcp_broker);

    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().join("config-gpui.local.toml");
    crate::config::Config::save_preference_path(
        crate::config::preferences::Preference::MachineVmMenubar(true),
        &local,
    )
    .unwrap();
    crate::config::Config::save_preference_path(
        crate::config::preferences::Preference::MachineMcpBroker(true),
        &local,
    )
    .unwrap();
    let text = std::fs::read_to_string(&local).unwrap();
    let loaded = crate::config::Config::parse(&text).unwrap();
    assert!(loaded.machine.vm_menubar);
    assert!(loaded.machine.mcp_broker);
}
