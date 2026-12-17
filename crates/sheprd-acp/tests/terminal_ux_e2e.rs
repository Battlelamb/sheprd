#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! End-to-end integration test driving the real compiled `sheprd-acp` binary:
//! auto-starts `sheprd-acp daemon`, spawns a real detached Unix `pty-holder`
//! via `new sh`, drives `send` → `capture` → `ls --json` → `pin --policy auto`
//! → `kill`, and cleanly stops the isolated daemon.

use std::{
    path::{Path, PathBuf},
    process::Output,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use sheprd_client::new_command;

fn sheprd_acp_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sheprd-acp"))
}

fn run_cli(state_dir: &Path, args: &[&str]) -> Output {
    let mut cmd = new_command(sheprd_acp_bin());
    cmd.args(args)
        .arg("--state-dir")
        .arg(state_dir)
        .env_remove("SHEPRD_DAEMON_STATE_DIR");
    cmd.output().expect("spawn sheprd-acp")
}

fn run_json(state_dir: &Path, args: &[&str]) -> Value {
    let output = run_cli(state_dir, args);
    assert!(
        output.status.success(),
        "sheprd-acp {args:?} failed ({:?}): stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    serde_json::from_slice(&output.stdout).expect("valid JSON output")
}

/// Ensures the isolated test daemon is stopped even if an assertion panics.
struct DaemonCleanup {
    state_dir: PathBuf,
}

impl Drop for DaemonCleanup {
    fn drop(&mut self) {
        let _ = new_command(sheprd_acp_bin())
            .args(["daemon", "stop", "--state-dir"])
            .arg(&self.state_dir)
            .output();
    }
}

fn short_tempdir() -> tempfile::TempDir {
    // macOS limits Unix domain socket paths to 104 bytes (`SUN_LEN`); `$TMPDIR`
    // under `/var/folders/...` easily exceeds that with `ptys/t-<uuid>.sock`.
    tempfile::Builder::new()
        .prefix("s-")
        .tempdir_in("/tmp")
        .unwrap_or_else(|_| tempfile::tempdir().unwrap())
}

#[test]
fn cli_end_to_end_new_send_capture_ls_pin_kill_against_real_daemon_and_pty_holder() {
    let tmp = short_tempdir();
    let state_dir = tmp.path().join("d");
    let work_dir = tmp.path().join("w");
    std::fs::create_dir_all(&work_dir).unwrap();
    let _cleanup = DaemonCleanup {
        state_dir: state_dir.clone(),
    };

    // 1. `new sh` auto-starts `sheprd-acp daemon` and spawns a real detached `pty-holder`.
    let created = {
        let mut cmd = new_command(sheprd_acp_bin());
        cmd.args(["new", "sh", "--cwd"])
            .arg(&work_dir)
            .args([
                "--label",
                "e2e-shell",
                "--no-attach",
                "--json",
                "--state-dir",
            ])
            .arg(&state_dir)
            .args(["--", "/bin/sh", "+m", "-s"]);
        let output = cmd.output().expect("spawn new sh");
        assert!(
            output.status.success(),
            "new sh failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        serde_json::from_slice::<Value>(&output.stdout).expect("valid terminal JSON")
    };
    let terminal_id = created["id"].as_str().expect("terminal id").to_owned();
    assert_eq!(created["label"].as_str(), Some("e2e-shell"));
    assert_eq!(created["run_state"].as_str(), Some("running"));

    // 2. `send` writes a command to the running shell.
    let sent = run_json(
        &state_dir,
        &["send", &terminal_id, "echo PR4_E2E_MARKER", "--json"],
    );
    assert_eq!(sent["ok"].as_bool(), Some(true));
    assert_eq!(sent["kind"].as_str(), Some("terminal"));

    // 3. `capture` observes the command output via the real `pty-holder` scrollback.
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut captured_text = String::new();
    while Instant::now() < deadline {
        let cap = run_json(
            &state_dir,
            &["capture", &terminal_id, "--lines", "30", "--json"],
        );
        captured_text = cap["text"].as_str().unwrap_or_default().to_owned();
        if captured_text.contains("PR4_E2E_MARKER") {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(
        captured_text.contains("PR4_E2E_MARKER"),
        "expected PR4_E2E_MARKER in captured output, got: {captured_text:?}"
    );

    // 4. `ls --json` reports the running shell with its label.
    let listed = run_json(&state_dir, &["ls", "--json"]);
    let terminals = listed["terminals"].as_array().expect("terminals array");
    assert!(
        terminals.iter().any(|t| {
            t["id"].as_str() == Some(terminal_id.as_str())
                && t["label"].as_str() == Some("e2e-shell")
        }),
        "expected terminal {terminal_id} in ls output: {listed}"
    );

    // 5. `pin --policy auto` updates the terminal's boot_policy in SQLite.
    let pinned = run_json(
        &state_dir,
        &["pin", &terminal_id, "--policy", "auto", "--json"],
    );
    assert_eq!(pinned["boot_policy"].as_str(), Some("auto_restart"));

    // 6. `kill` terminates the holder and removes the terminal from active `ls`.
    let killed = run_json(&state_dir, &["kill", &terminal_id, "--json"]);
    assert_eq!(killed["ok"].as_bool(), Some(true));
    assert_eq!(killed["action"].as_str(), Some("killed"));

    let after_kill = run_json(&state_dir, &["ls", "--json"]);
    let remaining = after_kill["terminals"].as_array().expect("terminals array");
    assert!(
        !remaining
            .iter()
            .any(|t| t["id"].as_str() == Some(terminal_id.as_str())),
        "killed terminal should no longer appear in ls: {after_kill}"
    );

    // 7. Verify `wait --until exit` observes real Stream 0 exit events.
    let short_shell = {
        let mut cmd = new_command(sheprd_acp_bin());
        cmd.args(["new", "sh", "--cwd"])
            .arg(&work_dir)
            .args([
                "--label",
                "short-shell",
                "--no-attach",
                "--json",
                "--state-dir",
            ])
            .arg(&state_dir)
            .args(["--", "/bin/sh", "+m", "-s"]);
        let output = cmd.output().expect("spawn short shell");
        assert!(output.status.success());
        serde_json::from_slice::<Value>(&output.stdout).expect("valid JSON")
    };
    let short_id = short_shell["id"]
        .as_str()
        .expect("short terminal id")
        .to_owned();
    let _ = run_json(&state_dir, &["send", &short_id, "exit 0", "--json"]);
    let waited = run_json(
        &state_dir,
        &[
            "wait",
            &short_id,
            "--until",
            "exit",
            "--timeout",
            "5",
            "--json",
        ],
    );
    assert_eq!(waited["until"].as_str(), Some("exit"));
    assert_eq!(waited["run_state"].as_str(), Some("exited"));

    // 8. Stop the isolated daemon cleanly.
    let stop = run_cli(&state_dir, &["daemon", "stop"]);
    assert!(
        stop.status.success(),
        "daemon stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
}
