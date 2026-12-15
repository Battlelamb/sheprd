#![allow(clippy::unwrap_used)]

use super::{
    bash_git::classify_bash_git_write,
    hook::{
        FileFingerprint, HookInputError, extract_hook_targets, find_stale_files, parse_hook_stdin,
    },
};
use crate::{
    cli::control::{ControlCommand, LockCommand, LockHookCommand, LockHooksCommand, parse},
    control::{
        client::{code, exit, status},
        protocol::ErrorCode,
    },
};
use serde_json::json;
use std::{ffi::OsString, path::Path};

fn parse_lock(args: &[&str]) -> Result<ControlCommand, crate::cli::CliError> {
    parse(OsString::from("lock"), args.iter().map(OsString::from)).map(|inv| inv.command)
}

#[test]
fn cli_parses_all_lock_subcommands_and_rejects_missing_args() {
    assert_eq!(
        parse_lock(&[]).unwrap(),
        ControlCommand::Lock(LockCommand::List {
            all: false,
            recent: false,
        })
    );
    assert_eq!(
        parse_lock(&["list", "--all"]).unwrap(),
        ControlCommand::Lock(LockCommand::List {
            all: true,
            recent: false,
        })
    );
    assert_eq!(
        parse_lock(&["list", "--recent"]).unwrap(),
        ControlCommand::Lock(LockCommand::List {
            all: false,
            recent: true,
        })
    );
    assert_eq!(
        parse_lock(&["--recent"]).unwrap(),
        ControlCommand::Lock(LockCommand::List {
            all: false,
            recent: true,
        })
    );
    assert_eq!(
        parse_lock(&[
            "claim", "src/a.rs", "src/b.rs", "--wait", "30", "--reason", "edit", "--hook"
        ])
        .unwrap(),
        ControlCommand::Lock(LockCommand::Claim {
            paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            all: false,
            wait: 30,
            reason: Some("edit".into()),
            hook: true,
        })
    );
    assert_eq!(
        parse_lock(&["claim", "--all"]).unwrap(),
        ControlCommand::Lock(LockCommand::Claim {
            paths: vec![],
            all: true,
            wait: 0,
            reason: None,
            hook: false,
        })
    );
    assert_eq!(
        parse_lock(&["release", "--all", "--hook-only"]).unwrap(),
        ControlCommand::Lock(LockCommand::Release {
            paths: vec![],
            all: true,
            hook_only: true,
        })
    );
    assert_eq!(
        parse_lock(&["check", "src/lib.rs"]).unwrap(),
        ControlCommand::Lock(LockCommand::Check {
            paths: vec!["src/lib.rs".into()],
        })
    );
    assert_eq!(
        parse_lock(&["unlock", "--force", "src/lib.rs"]).unwrap(),
        ControlCommand::Lock(LockCommand::Unlock {
            paths: vec!["src/lib.rs".into()],
            force: true,
        })
    );
    assert_eq!(
        parse_lock(&["hook", "pre-tool-use", "--wait", "45"]).unwrap(),
        ControlCommand::Lock(LockCommand::Hook(LockHookCommand::PreToolUse {
            wait: Some(45)
        }))
    );
    assert_eq!(
        parse_lock(&["hook", "release-turn"]).unwrap(),
        ControlCommand::Lock(LockCommand::Hook(LockHookCommand::ReleaseTurn))
    );
    assert_eq!(
        parse_lock(&["hooks", "install", "claude"]).unwrap(),
        ControlCommand::Lock(LockCommand::Hooks(LockHooksCommand::Install {
            agent: "claude".into()
        }))
    );

    assert!(parse_lock(&["claim"]).is_err());
    assert!(parse_lock(&["release"]).is_err());
    assert!(parse_lock(&["check"]).is_err());
    assert!(parse_lock(&["unlock", "src/lib.rs"]).is_err());
}

#[test]
fn deadlock_error_maps_to_exit_6_and_distinct_deadlock_json_code() {
    let error: crate::Error = crate::control::Error::Rejected {
        code: ErrorCode::Deadlock,
        message: "Deadlock detected".into(),
    }
    .into();
    assert_eq!(status(&error), exit::BUSY);
    assert_eq!(code(&error), "deadlock");
}

#[test]
fn bash_git_classifier_catches_writes_and_ignores_reads() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let sub = repo.join("crates/app");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();

    // Mutating commands resolve to repo root.
    for cmd in [
        "git add .",
        "git add src/a.rs && git commit -m 'fix'",
        "FOO=1 git checkout main",
        "git -C ../.. rebase origin/main",
        "git stash push -m wip",
        "git reset --hard HEAD",
        "git cherry-pick abc123",
        "git rm foo.txt",
        "git mv a.rs b.rs",
        "git branch -D old-feature",
        "echo ok && /usr/bin/git switch -c feat",
    ] {
        let targets = classify_bash_git_write(cmd, &sub).unwrap();
        assert_eq!(
            targets,
            vec![repo.clone()],
            "command should lock repo: {cmd}"
        );
    }

    // Read-only commands and non-git commands produce zero locks.
    for cmd in [
        "git status",
        "git diff --stat",
        "git log -n 5 --oneline",
        "git branch",
        "git stash list",
        "git stash show -p",
        "rg 'git commit' docs/",
        "echo 'git commit -m fake'",
        "cargo test -p sheprd-gpui",
    ] {
        let targets = classify_bash_git_write(cmd, &sub).unwrap();
        assert!(
            targets.is_empty(),
            "read-only command should not lock: {cmd} -> {targets:?}"
        );
    }
}

#[test]
fn bash_git_tracks_cd_subshells_and_blocks_unresolvable_targets() {
    let temp = tempfile::tempdir().unwrap();
    let repo_a = temp.path().join("repo-a");
    let repo_b = temp.path().join("repo-b");
    std::fs::create_dir_all(repo_a.join(".git")).unwrap();
    std::fs::create_dir_all(repo_b.join(".git")).unwrap();

    // `cd /repo-b && git commit` launched from repo-a must lock repo-b, not repo-a.
    let cd_cmd = format!("cd '{}' && git commit -am fix", repo_b.display());
    assert_eq!(
        classify_bash_git_write(&cd_cmd, &repo_a).unwrap(),
        vec![repo_b.clone()]
    );

    // Subshell `cd` restores outer directory afterwards.
    let subshell_cmd = format!(
        "(cd '{}' && git commit -am fix) && git add foo.rs",
        repo_b.display()
    );
    assert_eq!(
        classify_bash_git_write(&subshell_cmd, &repo_a).unwrap(),
        vec![repo_b.clone(), repo_a.clone()]
    );

    // `pushd` / `popd` tracks directory changes accurately.
    let pushd_cmd = format!(
        "pushd '{}' && git add . && popd && git commit -m ok",
        repo_b.display()
    );
    assert_eq!(
        classify_bash_git_write(&pushd_cmd, &repo_a).unwrap(),
        vec![repo_b.clone(), repo_a.clone()]
    );

    // `--work-tree` and `GIT_WORK_TREE` override cwd.
    let wt_cmd = format!("git --work-tree='{}' commit -am fix", repo_b.display());
    assert_eq!(
        classify_bash_git_write(&wt_cmd, &repo_a).unwrap(),
        vec![repo_b.clone()]
    );
    let env_cmd = format!("GIT_WORK_TREE='{}' git add .", repo_b.display());
    assert_eq!(
        classify_bash_git_write(&env_cmd, &repo_a).unwrap(),
        vec![repo_b.clone()]
    );

    // Unresolvable directory changes before a mutating git command must block.
    for cmd in [
        "cd \"$TARGET\" && git commit -am fix",
        "cd - && git add .",
        "test -d x || cd ../repo-b; git commit -am fix",
        "git -C \"$REPO\" rebase main",
    ] {
        assert!(
            classify_bash_git_write(cmd, &repo_a).is_err(),
            "dynamic/conditional target must be blocked: {cmd}"
        );
    }

    // Dynamic `cd` followed only by read-only git commands stays allowed.
    assert!(
        classify_bash_git_write("cd \"$TARGET\" && git status", &repo_a)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn hook_stdin_rejects_oversized_payload_instead_of_bypassing_locks() {
    let valid = br#"{"tool_name":"Write","tool_input":{"file_path":"/repo/a.rs"}}"#;
    assert!(parse_hook_stdin(&valid[..], 1024).unwrap().is_some());

    let oversized = format!(
        r#"{{"tool_name":"Write","tool_input":{{"file_path":"/repo/big.rs","content":"{}"}}}}"#,
        "x".repeat(2048)
    );
    assert_eq!(
        parse_hook_stdin(oversized.as_bytes(), 512),
        Err(HookInputError::Oversized(512))
    );
}

#[test]
fn hook_extractor_parses_edit_write_multiedit_notebook_patch_and_bash() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();

    let edit = extract_hook_targets(
        &json!({"tool_name": "Edit", "tool_input": {"file_path": "src/a.rs"}}),
        &repo,
    )
    .unwrap();
    assert_eq!(edit.len(), 1);
    assert_eq!(edit[0].path, repo.join("src/a.rs"));
    assert!(edit[0].check_stale);

    let multi = extract_hook_targets(
        &json!({
            "tool_name": "MultiEdit",
            "tool_input": {
                "file_path": "src/main.rs",
                "edits": [{"file_path": "src/other.rs"}]
            }
        }),
        &repo,
    )
    .unwrap();
    assert_eq!(multi.len(), 2);

    let nb = extract_hook_targets(
        &json!({"tool_name": "NotebookEdit", "tool_input": {"notebook_path": "nb.ipynb"}}),
        &repo,
    )
    .unwrap();
    assert_eq!(nb[0].path, repo.join("nb.ipynb"));

    let patch = extract_hook_targets(
        &json!({
            "tool_name": "apply_patch",
            "tool_input": {"patch": "*** Begin Patch\n*** Update File: src/x.rs\n*** Add File: src/y.rs\n*** End Patch"}
        }),
        &repo,
    )
    .unwrap();
    assert_eq!(patch.len(), 2);

    let bash_write = extract_hook_targets(
        &json!({"tool_name": "Bash", "tool_input": {"command": "git commit -m 'hi'"}}),
        &repo,
    )
    .unwrap();
    assert_eq!(bash_write.len(), 1);
    assert_eq!(bash_write[0].path, repo);
    assert!(!bash_write[0].check_stale);

    let bash_read = extract_hook_targets(
        &json!({"tool_name": "Bash", "tool_input": {"command": "git status"}}),
        &repo,
    )
    .unwrap();
    assert!(bash_read.is_empty());
}

#[test]
fn post_wait_stale_content_guard_detects_modifications_and_creation() {
    let temp = tempfile::tempdir().unwrap();
    let existing = temp.path().join("existing.rs");
    let created = temp.path().join("created.rs");
    std::fs::write(&existing, "v1").unwrap();

    let before = vec![
        (existing.clone(), FileFingerprint::capture(&existing)),
        (created.clone(), FileFingerprint::capture(&created)),
    ];
    assert!(find_stale_files(&before).is_empty());

    std::fs::write(&existing, "version two with different size").unwrap();
    std::fs::write(&created, "brand new").unwrap();
    let stale = find_stale_files(&before);
    assert_eq!(stale, vec![existing, created]);
    let _ = Path::new(".");
}
