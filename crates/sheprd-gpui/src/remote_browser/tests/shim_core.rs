use super::*;
use crate::remote_browser::install::SHIM;
use std::{
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

/// A host whose `herdr-core` is in `~/.local/bin` and records its arguments,
/// and the shim run in one of its terminals, outside any Herdr pane.
fn run(args: &[&str]) -> (tempfile::TempDir, Output) {
    run_in(args, None)
}

fn run_in(args: &[&str], cwd: Option<&std::path::Path>) -> (tempfile::TempDir, Output) {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let write = |path: std::path::PathBuf, text: &str| {
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    write(home.path().join("herdr-gpui"), SHIM);
    write(
        bin.join("herdr-core"),
        "#!/bin/sh\nfor arg in \"$@\"; do printf '%s\\n' \"$arg\"; done >\"$HOME/core.args\"\n",
    );
    let mut command = Command::new("/bin/sh");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = command
        .arg(home.path().join("herdr-gpui"))
        .args(args)
        .env_clear()
        // Never an installed herdr-core, which would answer for the
        // fixture in `~/.local/bin`.
        .env(
            "PATH",
            crate::test_system_path::without_installed(home.path()).unwrap(),
        )
        .env("HOME", home.path())
        .env("HC_TERMINAL_ID", "t3")
        .output()
        .unwrap();
    (home, output)
}

fn labels(home: &tempfile::TempDir) -> (Vec<String>, Vec<(String, String)>) {
    let text = std::fs::read_to_string(home.path().join("core.args")).unwrap();
    let args: Vec<String> = text.lines().map(str::to_owned).collect();
    let labels = args[2..]
        .iter()
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap();
            (name.to_owned(), value.to_owned())
        })
        .collect();
    (args, labels)
}

#[test]
fn in_a_herdr_2_terminal_a_request_is_labels_on_that_terminal() {
    let address = format!("https://example.com/{}", "a".repeat(100));
    let (home, output) = run(&["browser", "open", &address]);
    assert!(output.status.success(), "{output:?}");
    let (args, labels) = labels(&home);
    assert_eq!(&args[..2], ["label", "t3"]);
    let all = Request::all(&labels);
    assert_eq!(all.len(), 1, "{labels:?}");
    assert_eq!(all[0].pane, None);
    assert_eq!(
        all[0].action,
        Action::Open {
            address,
            focus: false
        }
    );
    // Every label is one of the request's, so the window can remove them all.
    assert!(labels.iter().all(|(name, _)| is_request_token(name)));
}

/// A folder for pages, not hidden as tempfile's own are.
fn pages() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::Builder::new().prefix("pages-").tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("my site");
    std::fs::create_dir_all(&folder).unwrap();
    (dir, folder)
}

#[test]
fn a_file_is_sent_as_its_absolute_path() {
    let (_dir, folder) = pages();
    std::fs::write(folder.join("100%.html"), "<p>hi</p>").unwrap();
    let (home, output) = run_in(&["browser", "open", "--focus", "100%.html"], Some(&folder));
    assert!(output.status.success(), "{output:?}");
    let (_, labels) = labels(&home);
    let all = Request::all(&labels);
    let expected = format!("{}/100%25.html", folder.display()).replace(' ', "%20");
    assert_eq!(
        all[0].action,
        Action::Open {
            address: expected.clone(),
            focus: true
        }
    );
    // The window reads it back as the file it names.
    let file = crate::browser::host_file::HostFile::from_path("host", &expected).unwrap();
    assert_eq!(file.path(), format!("{}/100%.html", folder.display()));
}

#[test]
fn files_a_window_would_refuse_are_refused_on_the_host() {
    let (_dir, folder) = pages();
    std::fs::write(folder.join(".secret.html"), "x").unwrap();
    let (home, output) = run_in(
        &["browser", "open", ".secret.html", "--json"],
        Some(&folder),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["error"]["code"], "usage");
    assert!(!home.path().join("core.args").exists());
    let (home, output) = run_in(&["browser", "open", "."], Some(&folder));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!home.path().join("core.args").exists());
}

#[test]
fn a_reload_from_a_herdr_2_terminal_uses_its_own_labels() {
    let (home, output) = run(&["browser", "reload"]);
    assert!(output.status.success(), "{output:?}");
    let (args, labels) = labels(&home);
    assert_eq!(&args[..2], ["label", "t3"]);
    assert_eq!(Request::all(&labels)[0].action, Action::Reload);
}

#[test]
fn feedback_shim_round_trips_with_a_core_peer() {
    let output = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/tests/test_remote_browser_feedback.py"
        ))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// `progress` travels the remote work channel, as `notes` and `worktree` do,
/// rather than being refused as a command the host cannot run.
#[test]
fn progress_reaches_the_remote_work_channel() {
    let (_home, output) = run(&["progress", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(
        help.contains("progress [PERCENT|busy|done|failed [PERCENT]|clear]"),
        "{help}"
    );
}
