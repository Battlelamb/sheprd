#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{MACOS_LABEL, ServiceConfig, render_launchd_plist, render_systemd_unit};
use std::path::PathBuf;

#[test]
fn launchd_plist_renders_and_escapes_arguments() {
    let config = ServiceConfig {
        program: PathBuf::from("/Applications/Sheprd & Friends/sheprd-machine-broker"),
        socket: Some(PathBuf::from("/tmp/broker.sock")),
        mcp_http: Some("127.0.0.1:7475".into()),
        tokens: Some(PathBuf::from("/tmp/tokens.json")),
        log_path: PathBuf::from("/tmp/broker.log"),
    };
    let plist = render_launchd_plist(MACOS_LABEL, &config);
    assert!(plist.contains(MACOS_LABEL));
    assert!(plist.contains("Sheprd &amp; Friends"));
    assert!(plist.contains("<string>--mcp-http</string>"));
    assert!(plist.contains("<string>127.0.0.1:7475</string>"));
    assert!(plist.contains("<key>KeepAlive</key>"));
}

#[test]
fn systemd_unit_quotes_paths_and_percent_signs() {
    let config = ServiceConfig {
        program: PathBuf::from("/usr/local/bin/sheprd-machine-broker"),
        socket: Some(PathBuf::from("/tmp/100%safe/broker.sock")),
        mcp_http: Some("127.0.0.1:7475".into()),
        tokens: None,
        log_path: PathBuf::from("/tmp/broker.log"),
    };
    let unit = render_systemd_unit(&config);
    assert!(unit.contains("ExecStart=\"/usr/local/bin/sheprd-machine-broker\" \"serve\""));
    assert!(unit.contains("100%%safe/broker.sock"));
    assert!(unit.contains("\"--mcp-http\" \"127.0.0.1:7475\""));
}
