use std::path::Path;

use super::super::service::{
    LAUNCHD_LABEL, SYSTEMD_UNIT_NAME, launchd_plist_path, render_launchd_plist,
    render_systemd_unit, systemd_unit_path,
};

#[test]
fn systemd_unit_uses_kill_mode_process_and_quotes_exe_path() {
    let unit = render_systemd_unit(Path::new("/usr/local/bin/sheprd-acp"));
    assert!(unit.contains("ExecStart=\"/usr/local/bin/sheprd-acp\" daemon serve"));
    assert!(unit.contains("KillMode=process"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("WantedBy=default.target"));
    assert!(!unit.contains("After=default.target"));
    assert_eq!(
        systemd_unit_path(Path::new("/home/alice/.config")),
        Path::new("/home/alice/.config/systemd/user").join(SYSTEMD_UNIT_NAME)
    );
}

#[test]
fn launchd_plist_sets_abandon_process_group_and_escapes_xml() {
    let plist = render_launchd_plist(Path::new("/Applications/Sheprd & Co/sheprd-acp"));
    assert!(plist.contains(&format!("<string>{LAUNCHD_LABEL}</string>")));
    assert!(plist.contains("<string>/Applications/Sheprd &amp; Co/sheprd-acp</string>"));
    assert!(plist.contains("<string>daemon</string>"));
    assert!(plist.contains("<string>serve</string>"));
    assert!(plist.contains("<key>AbandonProcessGroup</key>"));
    assert!(plist.contains("<key>KeepAlive</key>"));
    assert_eq!(
        launchd_plist_path(Path::new("/Users/alice")),
        Path::new("/Users/alice/Library/LaunchAgents/com.sheprd.daemon.plist")
    );
}
