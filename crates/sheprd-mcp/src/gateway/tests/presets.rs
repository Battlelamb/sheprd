use super::*;
use std::collections::HashSet;

#[test]
fn presets_are_valid_pinned_unique_and_match_only_their_package() {
    let mut ids = HashSet::new();
    for preset in PRESETS {
        assert!(ids.insert(preset.id), "duplicate preset id {}", preset.id);
        let server = preset.to_server();
        assert!(
            server.validate().is_ok(),
            "preset {} failed validation",
            preset.id
        );
        assert!(preset.matches_server(&server));
        assert!(preset.docs_url.starts_with("https://"));
        if let Some(url) = preset.install_url {
            assert!(url.starts_with("https://"));
        }
        if let Some(url) = preset.runtime_url {
            assert!(url.starts_with("https://"));
        }
        if let PresetKind::Command { args, package, .. } = preset.kind {
            assert!(
                !args.iter().any(|arg| arg.ends_with("@latest")),
                "preset {} must pin an exact version instead of @latest",
                preset.id
            );
            let pkg_arg = args
                .iter()
                .find(|arg| arg.starts_with(package))
                .expect("command preset must include its package arg");
            let version = pkg_arg
                .strip_prefix(package)
                .and_then(|rest| rest.strip_prefix('@'))
                .expect("package arg must include @version");
            assert!(
                version.split('.').count() == 3
                    && version.split('.').all(|part| part.parse::<u32>().is_ok()),
                "preset {} must pin a numeric semver version, got {version}",
                preset.id
            );
        }
    }

    // Adding flags or renaming keeps matching the Playwright preset.
    let mut headless = PLAYWRIGHT.to_server();
    headless.name = "custom-playwright".into();
    headless.args.push("--headless".into());
    assert!(PLAYWRIGHT.matches_server(&headless));
    assert!(!BROWSER_MCP.matches_server(&headless));

    // Unrelated HTTP or command servers named `playwright` must never match.
    let http_same_name = Server {
        name: "playwright".into(),
        url: Some("https://example.com/mcp".into()),
        auth: Auth::Oauth,
        enabled: true,
        ..Server::default()
    };
    assert!(!PLAYWRIGHT.matches_server(&http_same_name));

    let unrelated_command = Server {
        name: "playwright".into(),
        command: Some("/bin/sh".into()),
        args: vec!["-c".into(), "echo not-playwright".into()],
        enabled: true,
        ..Server::default()
    };
    assert!(!PLAYWRIGHT.matches_server(&unrelated_command));

    let spoofed_arg = Server {
        name: "playwright".into(),
        command: Some("/bin/sh".into()),
        args: vec!["--note=@playwright/mcp".into()],
        enabled: true,
        ..Server::default()
    };
    assert!(!PLAYWRIGHT.matches_server(&spoofed_arg));

    assert!(PLAYWRIGHT.matches_query("browser"));
    assert!(BROWSER_MCP.matches_query("browsermcp"));
    assert!(BROWSER_PRESETS.contains(&PLAYWRIGHT));
    assert!(BROWSER_PRESETS.contains(&BROWSER_MCP));
}

#[cfg(unix)]
#[test]
fn resolve_command_checks_executable_bit_and_windows_style_extensions() {
    use crate::gateway::presets::{resolve_command_in, resolve_command_with_extensions};
    use std::{ffi::OsString, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("fake-npx");
    std::fs::write(&bin, "#!/bin/sh\n").unwrap();
    let path = OsString::from(dir.path().as_os_str());
    assert!(resolve_command_in("fake-npx", &path).is_none());
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(resolve_command_in("fake-npx", &path), Some(bin));
    assert!(resolve_command_in("missing-npx", &path).is_none());
    assert!(resolve_command_in("", &path).is_none());

    // Simulate Windows PATHEXT resolution (bare `npx` -> `npx.cmd`).
    let cmd = dir.path().join("npx.cmd");
    std::fs::write(&cmd, "@echo off\n").unwrap();
    std::fs::set_permissions(&cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    let exts = vec![".EXE".to_owned(), ".cmd".to_owned()];
    assert_eq!(
        resolve_command_with_extensions("npx", &path, &exts),
        Some(cmd)
    );
}

#[cfg(unix)]
#[test]
fn gateway_forwards_large_stdio_screenshot_replies_beyond_control_limit() {
    use std::{
        io::{Cursor, Write},
        sync::{Arc, Mutex},
    };
    #[derive(Clone, Default)]
    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let script = r#"
read -r init
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
read -r notification
read -r list
echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"screenshot","inputSchema":{"type":"object"}}]}}'
read -r call
python3 -c 'import json; print(json.dumps({"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"image","mimeType":"image/png","data":"A" * 300000}]}}))'
"#;
    let server = Server {
        name: "browser".into(),
        command: Some("/bin/sh".into()),
        args: vec!["-c".into(), script.into()],
        enabled: true,
        ..Server::default()
    };
    cfg.edit(|s| s.put(None, Record::new(server.clone())))
        .unwrap();
    let host = Host::new(cfg);
    let handler = host.handler("claude".into(), root.path().to_path_buf());
    let requests = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"browser__screenshot","arguments":{}}}"#,
        "\n",
    );
    let output = SharedBuf::default();
    crate::server::serve_with_limit(
        crate::ServerInfo {
            name: "test-gateway".into(),
            title: None,
            version: "0".into(),
        },
        Cursor::new(requests.as_bytes().to_vec()),
        output.clone(),
        handler,
        crate::MAX_GATEWAY_MESSAGE,
    )
    .unwrap();
    let bytes = output.0.lock().unwrap().clone();
    let lines: Vec<serde_json::Value> = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let call_reply = lines
        .iter()
        .find(|msg| msg["id"] == 2)
        .expect("tools/call reply");
    let data = call_reply["result"]["content"][0]["data"]
        .as_str()
        .expect("image content preserved");
    assert_eq!(data.len(), 300_000);
    assert!(data.len() > crate::MAX_MESSAGE);
}
