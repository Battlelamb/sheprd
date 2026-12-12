#![allow(clippy::unwrap_used)]
use super::*;

fn kept(branch: &str, linked: bool) -> WorkspaceTarget {
    WorkspaceTarget::kept(&sheprd_session::Workspace {
        ahead_behind: None,
        branch: Some(branch.into()),
        cwd: "/work/repo".into(),
        custom_label: false,
        id: "w1".into(),
        keeper: sheprd_session::Keeper::App,
        label: "repo".into(),
        status: sheprd_backend::AgentStatus::Idle,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: Some(sheprd_session::Worktree {
            key: "/work/repo/.git".into(),
            label: "repo".into(),
            linked,
        }),
    })
}

fn create(branch: &str, base: &str) -> Ask {
    Ask::Create {
        branch: branch.into(),
        base: base.into(),
        label: None,
    }
}

#[test]
fn a_named_base_starts_from_that_local_branch() {
    let target = kept("feat/busy", false);
    assert_eq!(
        cli_ask(&target, "feat/new".into(), Some("main")).unwrap(),
        create("feat/new", "refs/heads/main")
    );
}

#[test]
fn a_resolved_base_is_a_full_branch_ref_or_a_commit_id() {
    let target = kept("feat/busy", false);
    assert_eq!(
        cli_ask(&target, "feat/new".into(), Some("refs/heads/release/1")).unwrap(),
        create("feat/new", "refs/heads/release/1")
    );
    let id = "0123456789abcdef0123456789abcdef01234567";
    assert_eq!(
        cli_ask(&target, "feat/new".into(), Some(id)).unwrap(),
        create("feat/new", id)
    );
}

#[test]
fn head_as_the_base_starts_from_the_checked_out_commit() {
    let target = kept("feat/busy", false);
    assert_eq!(
        cli_ask(&target, "feat/new".into(), Some("HEAD")).unwrap(),
        create("feat/new", "HEAD")
    );
}

#[test]
fn without_a_base_a_main_checkout_starts_from_head() {
    let target = kept("feat/busy", false);
    assert_eq!(
        cli_ask(&target, "feat/new".into(), None).unwrap(),
        create("feat/new", "HEAD")
    );
}

#[test]
fn without_a_base_a_linked_checkout_starts_from_its_own_branch() {
    // Git reads the repository through the main checkout, whose `HEAD` is
    // another branch; the dialog starts from the linked checkout's branch.
    let target = kept("feat/busy", true);
    assert_eq!(
        cli_ask(&target, "feat/new".into(), None).unwrap(),
        create("feat/new", "refs/heads/feat/busy")
    );
}

#[test]
fn an_invalid_branch_or_base_is_refused_before_git_runs() {
    let target = kept("main", false);
    for (branch, base) in [
        ("bad..name", None),
        ("-flag", None),
        ("", None),
        ("feat/new", Some("-flag")),
        ("feat/new", Some("a..b")),
        ("feat/new", Some("")),
        ("feat/new", Some("refs/heads/-flag")),
        ("feat/new", Some("refs/heads/")),
    ] {
        assert!(
            cli_ask(&target, branch.into(), base).is_err(),
            "{branch:?} from {base:?}"
        );
    }
}
