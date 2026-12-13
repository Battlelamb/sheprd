#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::*;
use std::fs;
fn fixture() -> (tempfile::TempDir, Checkout) {
    let d = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let output = sheprd_client::new_command("git")
            .current_dir(d.path())
            .args(args)
            .env("GIT_CONFIG_GLOBAL", d.path().join("no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "demo"]);
    for (k, v) in [
        ("user.name", "Example"),
        ("user.email", "one@example.invalid"),
        ("commit.gpgSign", "false"),
        ("core.hooksPath", ".git/empty-hooks"),
    ] {
        git(&["config", k, v]);
    }
    git(&["commit", "-q", "-m", "initial", "--allow-empty"]);
    let repo = claim::resolve(d.path().to_str().unwrap(), "demo").unwrap();
    (
        d,
        Checkout {
            repo,
            identity: "demo".into(),
            github: false,
            deadline: Instant::now() + Duration::from_secs(45),
        },
    )
}
fn req(action: Action) -> Request {
    serde_json::from_value(
        serde_json::json!({"action":action,"id":"f15a6df0-78a4-4938-85e6-5154a803d1e7"}),
    )
    .unwrap()
}
fn request(c: &Checkout, action: Action, paths: &[&str]) -> Request {
    Request {
        snapshot: c.status().unwrap().snapshot,
        paths: paths.iter().map(|v| v.to_string()).collect(),
        ..req(action)
    }
}
#[test]
fn staged_only_and_stale_index() {
    let (d, c) = fixture();
    fs::write(d.path().join("example.txt"), "first\n").unwrap();
    fs::write(d.path().join("notes"), "private\n").unwrap();
    let stage = request(&c, Action::Stage, &["example.txt"]);
    c.execute(&stage, &|| Ok(())).unwrap();
    fs::write(d.path().join("example.txt"), "second\n").unwrap();
    let mut diff = request(&c, Action::Diff, &["example.txt"]);
    assert!(
        c.execute(&diff, &|| Ok(()))
            .unwrap()
            .message
            .contains("+second")
    );
    diff.staged = true;
    assert!(
        !c.execute(&diff, &|| Ok(()))
            .unwrap()
            .message
            .contains("second")
    );
    let mut commit = request(&c, Action::Commit, &[]);
    commit.message = "First change".into();
    c.execute(&request(&c, Action::Stage, &["notes"]), &|| Ok(()))
        .unwrap();
    assert!(matches!(c.execute(&commit, &|| Ok(())), Err(Error::Stale)));
    c.execute(&request(&c, Action::Unstage, &["notes"]), &|| Ok(()))
        .unwrap();
    commit.snapshot = c.status().unwrap().snapshot;
    c.execute(&commit, &|| Ok(())).unwrap();
    assert_eq!(c.value(&["show", "HEAD:example.txt"]).unwrap(), "first");
    assert_eq!(
        c.value(&["ls-tree", "--name-only", "HEAD"]).unwrap(),
        "example.txt"
    );
    let log = c
        .execute(&request(&c, Action::History, &[]), &|| Ok(()))
        .unwrap();
    assert_eq!(log.history.len(), 2);
}
#[test]
fn stale_working_file_cannot_be_discarded() {
    let (d, c) = fixture();
    fs::write(d.path().join("draft"), "before").unwrap();
    let discard = request(&c, Action::Discard, &["draft"]);
    fs::write(d.path().join("draft"), "after!").unwrap();
    assert!(matches!(c.execute(&discard, &|| Ok(())), Err(Error::Stale)));
    assert!(
        c.execute(&request(&c, Action::Stage, &["../draft"]), &|| Ok(()))
            .is_err()
    );
    assert!(d.path().join("draft").exists());
}
#[test]
fn receipt_is_device_scoped_and_never_reexecutes() {
    let d = tempfile::tempdir().unwrap();
    let mut r = req(Action::Commit);
    let ok = receipts::record(d.path(), "one", &r, || Ok(Reply::text("done"))).unwrap();
    assert_eq!(ok.message, "done");
    assert_eq!(
        receipts::record(d.path(), "one", &r, || panic!("replayed"))
            .unwrap()
            .message,
        "done"
    );
    assert!(matches!(
        receipts::read(d.path(), "two", &r.id),
        Err(Error::Uncertain)
    ));
    r.message = "other".into();
    assert!(matches!(
        receipts::record(d.path(), "one", &r, || panic!("replayed")),
        Err(Error::Invalid)
    ));
}
#[test]
fn stale_workspace_and_in_progress_operation_block_writes() {
    let (d, c) = fixture();
    fs::write(d.path().join("draft"), "before").unwrap();
    let r = request(&c, Action::Stage, &["draft"]);
    assert!(matches!(
        c.execute(&r, &|| Err(Error::Stale)),
        Err(Error::Stale)
    ));
    fs::write(c.repo.git_dir.join("rebase-merge"), "").unwrap();
    assert!(matches!(
        c.execute(&request(&c, Action::Stage, &["draft"]), &|| Ok(())),
        Err(Error::Conflict)
    ));
}

#[test]
fn publish_is_disabled_without_host_consent() {
    let (_d, c) = fixture();
    let mut preview = request(&c, Action::Preview, &[]);
    preview.purpose = Some(Action::Create);
    assert!(matches!(
        c.execute(&preview, &|| Ok(())),
        Err(Error::Destination)
    ));
}

#[test]
fn fast_forward_only_with_clean_worktree_and_reviewed_tip() {
    let (d, c) = fixture();
    let first = c.head().unwrap();
    c.git(&["commit", "--allow-empty", "-m", "next"]).unwrap();
    let second = c.head().unwrap();
    c.git(&["update-ref", "refs/remotes/origin/demo", &second])
        .unwrap();
    c.git(&[
        "config",
        "remote.origin.fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    ])
    .unwrap();
    c.git(&[
        "config",
        "remote.origin.url",
        "https://example.invalid/demo",
    ])
    .unwrap();
    c.git(&["config", "branch.demo.remote", "origin"]).unwrap();
    c.git(&["config", "branch.demo.merge", "refs/heads/demo"])
        .unwrap();
    c.git(&["update-ref", "refs/heads/demo", &first, &second])
        .unwrap();
    fs::write(d.path().join("draft"), "draft").unwrap();
    let ff = request(&c, Action::FastForward, &[]);
    assert!(matches!(c.execute(&ff, &|| Ok(())), Err(Error::Stale)));
    fs::remove_file(d.path().join("draft")).unwrap();
    let ff = request(&c, Action::FastForward, &[]);
    c.execute(&ff, &|| Ok(())).unwrap();
    assert_eq!(c.head().unwrap(), second);
}

#[cfg(unix)]
fn commit_with_hook(body: &str) -> (tempfile::TempDir, Checkout, Result<Reply>) {
    use std::os::unix::fs::PermissionsExt;
    let (dir, c) = fixture();
    fs::write(dir.path().join("reviewed"), "original\n").unwrap();
    fs::write(dir.path().join("other"), "unrelated\n").unwrap();
    c.git(&["add", "reviewed"]).unwrap();
    let hooks = c.repo.git_dir.join("empty-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let path = hooks.join("pre-commit");
    fs::write(&path, format!("#!/bin/sh\nset -e\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mut commit = request(&c, Action::Commit, &[]);
    commit.message = "Reviewed".into();
    let result = c.execute(&commit, &|| Ok(()));
    assert!(!c.repo.git_dir.join("index.lock").exists());
    (dir, c, result)
}

#[cfg(unix)]
#[test]
fn hook_stages_into_committed_index_and_excludes_competing_writer() {
    let (_dir, c, result) = commit_with_hook(
        r#"if (unset GIT_INDEX_FILE; git add other); then exit 1; fi
echo formatted >reviewed
git add reviewed"#,
    );
    result.unwrap();
    assert_eq!(c.value(&["show", "HEAD:reviewed"]).unwrap(), "formatted");
    assert_eq!(c.value(&["show", ":reviewed"]).unwrap(), "formatted");
    assert_eq!(c.value(&["diff", "--cached", "--name-only"]).unwrap(), "");
    assert_eq!(c.value(&["status", "--porcelain"]).unwrap(), "?? other");
}

#[cfg(unix)]
#[test]
fn failed_hook_does_not_publish_index() {
    let (_dir, c, result) = commit_with_hook("git add other\nexit 1");
    assert!(matches!(result, Err(Error::Declined)));
    assert_eq!(c.value(&["ls-files"]).unwrap(), "reviewed");
    assert_eq!(c.value(&["log", "-1", "--format=%s"]).unwrap(), "initial");
}

#[cfg(unix)]
#[test]
fn unexpected_index_replacement_is_preserved_and_reported_as_uncertain() {
    let (_dir, c, result) = commit_with_hook(
        r#"cp .git/index .git/competitor
GIT_INDEX_FILE="$PWD/.git/competitor" git add other
mv .git/competitor .git/index"#,
    );
    assert!(matches!(result, Err(Error::Uncertain)));
    assert_eq!(
        c.value(&["diff", "--cached", "--name-only"]).unwrap(),
        "other"
    );
    assert_eq!(c.value(&["log", "-1", "--format=%s"]).unwrap(), "Reviewed");
}

#[test]
fn https_verifies_even_with_repository_specific_overrides() {
    let (_dir, c) = fixture();
    let url = "https://github.com/bird/nest.git";
    for scope in [
        "http".to_owned(),
        "http.https://github.com/".into(),
        format!("http.{url}"),
    ] {
        c.git(&["config", &format!("{scope}.sslVerify"), "false"])
            .unwrap();
        c.git(&["config", &format!("{scope}.followRedirects"), "true"])
            .unwrap();
    }
    for (name, expected) in [
        ("http.sslverify", "true"),
        ("http.followredirects", "false"),
    ] {
        let mut cmd = c.https_command(url).unwrap();
        cmd.args(["config", "--get-urlmatch", name, url]);
        let (ok, out) =
            sheprd_github::pull_request::run_bytes(&mut cmd, c.deadline, &|| false, 1024).unwrap();
        assert!(ok);
        assert_eq!(String::from_utf8(out).unwrap().trim(), expected);
    }
}

#[test]
fn push_and_fetch_refuse_matching_custom_trust_roots_before_network() {
    let (_dir, c) = fixture();
    let url = "https://github.com/bird/nest.git";
    c.git(&["remote", "add", "origin", url]).unwrap();
    c.git(&[
        "config",
        "http.https://elsewhere.invalid/.sslCAInfo",
        "other",
    ])
    .unwrap();
    c.https_command(url).unwrap();
    for key in ["http.sslCAInfo", "http.https://github.com/bird/.sslCAPath"] {
        c.git(&["config", key, "untrusted"]).unwrap();
        assert!(matches!(c.https_command(url), Err(Error::Destination)));
        let fetch = request(&c, Action::Fetch, &[]);
        assert!(matches!(
            c.execute(&fetch, &|| Ok(())),
            Err(Error::Destination)
        ));
        c.git(&["config", "--unset", key]).unwrap();
    }
}
