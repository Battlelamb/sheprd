#![allow(clippy::unwrap_used)]

use super::*;
use crate::checkpoint::{KEEP, TurnLink, turns::Boundary};
use std::{fs, path::Path, process::Command};

const KEY: TurnKey = TurnKey { chat: 9, entry: 4 };

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(["-c", "user.name=test", "-c", "user.email=test@example.org"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success());
}

fn fixture() -> (tempfile::TempDir, String) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("file"), "base").unwrap();
    fs::write(root.join(".gitignore"), "private\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "start"]);
    fs::write(root.join("file"), "earlier change").unwrap();
    let checkout = Checkout::new(
        Host::Local,
        root.join(".git").to_str().unwrap(),
        Some("main"),
    )
    .unwrap();
    super::super::run(&checkout, &script::capture(&checkout, "start", "01", KEEP)).unwrap();
    fs::write(root.join("file"), "after").unwrap();
    fs::write(root.join("new"), "created").unwrap();
    fs::write(root.join("private"), "ignored").unwrap();
    let link = TurnLink {
        key: KEY,
        before: "01".into(),
    };
    super::super::run(
        &checkout,
        &script::capture_at(&checkout, "end", "02", KEEP, &Boundary::End(link)),
    )
    .unwrap();
    (temp, root.to_str().unwrap().into())
}

#[test]
fn restores_linked_files_and_keeps_the_after_checkpoint() {
    let (temp, root) = fixture();
    let path = temp.path();
    assert!(preview(&root, TurnKey { entry: 5, ..KEY }).is_err());
    let plan = preview(&root, KEY).unwrap();
    assert_eq!(plan.backup(), "02");
    assert!(plan.changes().contains("new"));
    assert!(path.join("new").exists());
    let checkout = plan.checkout.clone();
    let index = fs::read(path.join(".git/index")).unwrap();
    plan.restore().unwrap();
    assert_eq!(
        fs::read_to_string(path.join("file")).unwrap(),
        "earlier change"
    );
    assert!(!path.join("new").exists());
    assert_eq!(fs::read_to_string(path.join("private")).unwrap(), "ignored");
    assert_eq!(fs::read(path.join(".git/index")).unwrap(), index);
    assert_eq!(direct::list(&checkout, direct::here).unwrap()[0].id, "02");
    assert!(preview(&root, KEY).is_err());
}

#[test]
fn rechecks_after_confirmation_and_refuses_staged_or_concurrent_work() {
    let (temp, root) = fixture();
    let plan = preview(&root, KEY).unwrap();
    let resolved = git::claim::resolve(&root, "main").unwrap();
    let claim = git::claim::claim(&resolved).unwrap();
    assert!(matches!(
        plan.restore(),
        Err(crate::Error::Checkpoint(Error::Claimed))
    ));
    drop(claim);
    let plan = preview(&root, KEY).unwrap();
    let file = temp.path().join("file");
    fs::write(&file, "later").unwrap();
    assert!(matches!(
        plan.restore(),
        Err(crate::Error::Checkpoint(Error::Rewind))
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "later");
    fs::write(&file, "after").unwrap();
    git(temp.path(), &["add", "file"]);
    assert!(preview(&root, KEY).is_err());
}

#[test]
fn refuses_a_replaced_baseline_even_with_matching_files() {
    let (temp, root) = fixture();
    let plan = preview(&root, KEY).unwrap();
    let script = format!(
        "{}g update-ref \"$namespace\"01 HEAD\n",
        script::prelude(&plan.checkout)
    );
    super::super::run(&plan.checkout, &script).unwrap();
    assert!(plan.restore().is_err());
    assert_eq!(
        fs::read_to_string(temp.path().join("file")).unwrap(),
        "after"
    );
}
