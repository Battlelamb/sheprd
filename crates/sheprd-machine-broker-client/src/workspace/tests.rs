#![allow(clippy::unwrap_used)]

use super::context_of;
use std::{fs, path::Path};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn label(dir: &Path) -> Option<String> {
    context_of(dir).map(|context| context.label())
}

#[test]
fn main_checkout_is_named_after_its_folder_and_branch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("forecast");
    write(&root.join(".git/HEAD"), "ref: refs/heads/feat/week-view\n");
    let nested = root.join("src/ui");
    fs::create_dir_all(&nested).unwrap();
    assert_eq!(label(&nested).as_deref(), Some("forecast / feat/week-view"));

    write(&root.join(".git/HEAD"), "0123456789abcdef\n");
    assert_eq!(label(&root).as_deref(), Some("forecast"));
}

#[test]
fn linked_worktree_is_named_after_its_repository_and_own_folder() {
    let temp = tempfile::tempdir().unwrap();
    let git_dir = temp.path().join("forecast/.git/worktrees/wt1");
    write(&git_dir.join("commondir"), "../..\n");
    write(&git_dir.join("HEAD"), "ref: refs/heads/other\n");
    let worktree = temp.path().join("elsewhere/fix-timezones");
    write(
        &worktree.join(".git"),
        &format!("gitdir: {}\n", git_dir.display()),
    );
    assert_eq!(
        label(&worktree).as_deref(),
        Some("forecast / fix-timezones")
    );
}

#[test]
fn bare_repositories_and_submodules_keep_their_own_names() {
    let temp = tempfile::tempdir().unwrap();
    let git_dir = temp.path().join("storefront.git/worktrees/pay");
    write(&git_dir.join("commondir"), "../..\n");
    let worktree = temp.path().join("pay");
    write(
        &worktree.join(".git"),
        &format!("gitdir: {}\n", git_dir.display()),
    );
    assert_eq!(label(&worktree).as_deref(), Some("storefront / pay"));

    let module = temp.path().join("app/.git/modules/kit");
    write(&module.join("HEAD"), "ref: refs/heads/main\n");
    let checkout = temp.path().join("app/kit");
    write(&checkout.join(".git"), "gitdir: ../.git/modules/kit\n");
    assert_eq!(label(&checkout).as_deref(), Some("kit / main"));
}

#[test]
fn unreadable_git_files_and_over_long_names_never_fail_a_session() {
    let temp = tempfile::tempdir().unwrap();
    let broken = temp.path().join("broken");
    write(&broken.join(".git"), "not a link\n");
    assert_eq!(label(&broken), None);
    assert_eq!(label(&temp.path().join("missing")), None);

    let root = temp.path().join("forecast");
    let long = "b".repeat(200);
    write(
        &root.join(".git/HEAD"),
        &format!("ref: refs/heads/{long}\n"),
    );
    assert_eq!(label(&root).as_deref(), Some("forecast"));
}
