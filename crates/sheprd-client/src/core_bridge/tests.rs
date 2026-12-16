use super::*;
use std::{io::Read, path::PathBuf};

/// A private folder standing in for the host's home, its name quoted so the
/// script must keep paths in variables.
fn home(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "sheprd-core-bridge-{}-{name} ' x",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".local/bin")).unwrap();
    root
}

/// Whether the machine running the tests has a core in one of the fixed
/// system locations, which a fake home cannot hide; a test that needs a host
/// without a core is skipped there.
fn system_core() -> bool {
    [
        "/opt/homebrew/bin/herdr-core",
        "/usr/local/bin/herdr-core",
        "/home/linuxbrew/.linuxbrew/bin/herdr-core",
        "/nix/var/nix/profiles/default/bin/herdr-core",
        "/run/current-system/sw/bin/herdr-core",
        "/Applications/Sheprd.app/Contents/MacOS/herdr-core",
    ]
    .iter()
    .any(|path| std::path::Path::new(path).exists())
}

/// The bridge command run by `/bin/sh` here rather than by `ssh` there.
fn local(home: &std::path::Path) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .env_clear()
        .env("HOME", home)
        .env("PATH", home.join("empty"));
    command
}

#[test]
fn the_core_inherits_more_descriptors_on_macos_without_changing_the_hard_limit() {
    let root = home("file-limit");
    crate::test_executable::write(
        root.join(".local/bin/herdr-core"),
        "#!/bin/sh\nulimit -Sn\nulimit -Hn\n",
        0o700,
    )
    .unwrap();
    // Lower both limits in the child only. The kernel ceiling on macOS
    // exceeds this hard limit, so trying it unclamped would leave us at 64.
    let bridge = format!(
        "set -eu\nUSER=test\nulimit -Sn 64\nulimit -Hn 128\n{}",
        script()
    );
    let output = local(&root).arg(bridge).output().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let soft = if cfg!(target_os = "macos") { 128 } else { 64 };
    let ready = String::from_utf8_lossy(ssh::READY);
    assert_eq!(output.stdout, format!("\n{ready}{soft}\n128\n").as_bytes());
}

#[test]
fn the_bridge_runs_the_installed_core_as_connect_after_the_banner() {
    let root = home("connect");
    crate::test_executable::write(
        root.join(".local/bin/herdr-core"),
        "#!/bin/sh\n[ \"$1\" = connect ] && [ $# -eq 1 ] || exit 3\nexec /bin/cat\n",
        0o700,
    )
    .unwrap();
    let mut bridge = command(local(&root), &AtomicBool::new(false)).unwrap();
    bridge.write_all(b"hello\n").unwrap();
    bridge.flush().unwrap();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let mut echoed = Vec::new();
    while !echoed.ends_with(b"\n") && Instant::now() < deadline {
        let mut byte = [0];
        match bridge.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => echoed.push(byte[0]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {}
            Err(error) => panic!("{error}"),
        }
    }
    assert_eq!(echoed, b"hello\n");
    drop(bridge);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_host_without_a_core_is_missing_rather_than_unreachable() {
    if system_core() {
        return;
    }
    let root = home("missing");
    let Err(error) = command(local(&root), &AtomicBool::new(false)) else {
        panic!("a host without herdr-core bridged");
    };
    assert!(
        matches!(error, crate::Error::CoreBridge(Error::Missing)),
        "{error:?}"
    );
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_core_that_cannot_run_is_skipped_for_the_next_location() {
    if system_core() {
        return;
    }
    let root = home("skip");
    // Not executable, so the search moves on and finds none.
    std::fs::write(root.join(".local/bin/herdr-core"), "#!/bin/sh\n").unwrap();
    assert!(matches!(
        command(local(&root), &AtomicBool::new(false)),
        Err(crate::Error::CoreBridge(Error::Missing))
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_windows_bridge_starts_the_core_as_connect_after_the_banner() {
    let encoded = powershell_command();
    let base64 = encoded.rsplit(' ').next().unwrap();
    let utf16 = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, base64).unwrap();
    let units: Vec<u16> = utf16
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let script = String::from_utf16(&units).unwrap();
    assert!(script.contains("herdr-core.exe"));
    assert!(script.contains("-ArgumentList connect"));
    let ready = script.find("herdr-remote-output-ready:1").unwrap();
    assert!(ready < script.find("Start-Process").unwrap());
    assert!(script.contains("exit 127"));
}

#[test]
fn scripts_find_the_core_the_bridge_runs_even_with_unset_variables() {
    let root = home("locate");
    let core = root.join(".local/bin/herdr-core");
    crate::test_executable::write(&core, "#!/bin/sh\n", 0o700).unwrap();
    let script = format!("set +u\n{}\nprintf '%s' \"$herdr_core\"", locate_script());
    let found = local(&root).arg(&script).output().unwrap();
    assert!(found.status.success(), "{found:?}");
    assert_eq!(found.stdout, core.to_string_lossy().as_bytes());
    std::fs::remove_file(&core).unwrap();
    if !system_core() {
        let missing = local(&root).arg(&script).output().unwrap();
        assert!(missing.stdout.is_empty(), "{missing:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_core_bundled_in_a_sheprd_app_is_found_after_the_installed_ones() {
    // A Mac added as a nearby Sheprd has no core but its app's.
    let root = home("bundle");
    let bundled = root.join("Applications/Sheprd.app/Contents/MacOS/herdr-core");
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    crate::test_executable::write(&bundled, "#!/bin/sh\n", 0o700).unwrap();
    let script = format!("set +u\n{}\nprintf '%s' \"$herdr_core\"", locate_script());
    if !system_core() {
        let found = local(&root).arg(&script).output().unwrap();
        assert_eq!(found.stdout, bundled.to_string_lossy().as_bytes());
    }
    // A core installed on its own still comes first.
    let installed = root.join(".local/bin/herdr-core");
    crate::test_executable::write(&installed, "#!/bin/sh\n", 0o700).unwrap();
    let found = local(&root).arg(&script).output().unwrap();
    assert_eq!(found.stdout, installed.to_string_lossy().as_bytes());
    std::fs::remove_dir_all(root).unwrap();
}
