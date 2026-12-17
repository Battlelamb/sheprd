#![allow(clippy::unwrap_used)]

use super::*;

fn checkout(repo_key: &str, branch: &str, path: &str, busy: bool) -> AutoPullCheckout {
    AutoPullCheckout {
        input: Input {
            repo_key: Some(repo_key.into()),
            branch: branch.into(),
            checkout: Some(path.into()),
        },
        busy,
    }
}

#[test]
fn pulled_flash_formats_single_and_multiple_branches_with_repo_context() {
    assert_eq!(pulled_flash(&[]), None);

    let one = vec![Pulled {
        repo_key: "/Users/dev/herdr-gpui/.git".into(),
        branches: vec!["main".into()],
    }];
    let flash = pulled_flash(&one).unwrap();
    assert_eq!(
        flash.text,
        fl!("window-notices-auto-pulled-branch", branch = "main")
    );
    assert!(flash.text.contains("main"), "{}", flash.text);
    assert_eq!(flash.detail.as_deref(), Some("herdr-gpui"));
    assert_eq!(flash.icon, Some("icons/git-branch.svg"));

    // Single branch with no resolvable repository name does not duplicate the branch.
    let no_repo = vec![Pulled {
        repo_key: String::new(),
        branches: vec!["main".into()],
    }];
    let flash = pulled_flash(&no_repo).unwrap();
    assert_eq!(
        flash.text,
        fl!("window-notices-auto-pulled-branch", branch = "main")
    );
    assert_eq!(flash.detail, None);

    // Multiple branches in one repository name the repo and summarize branches.
    let same_repo = vec![Pulled {
        repo_key: "/Users/dev/herdr-gpui/.git".into(),
        branches: vec!["main".into(), "feat".into(), "fix".into()],
    }];
    let flash = pulled_flash(&same_repo).unwrap();
    assert!(flash.text.contains('3'), "{}", flash.text);
    assert_eq!(flash.detail.as_deref(), Some("herdr-gpui · main, feat +1"));

    // Branches across multiple repositories summarize the repositories.
    let many = vec![
        Pulled {
            repo_key: "/repo-a/.git".into(),
            branches: vec!["main".into(), "feat".into()],
        },
        Pulled {
            repo_key: "/repo-b/.git".into(),
            branches: vec!["develop".into()],
        },
    ];
    let flash = pulled_flash(&many).unwrap();
    assert!(flash.text.contains('3'), "{}", flash.text);
    assert_eq!(flash.detail.as_deref(), Some("repo-a, repo-b"));
}

#[test]
fn service_stays_idle_when_disabled_and_releases_after_grace_period() {
    let mut service = AutoPullService::default();
    let win = EntityId::from(1_u64);
    let t0 = Instant::now();
    assert!(service.poll(win, false, Vec::new(), t0).is_empty());
    assert!(service.wanted.is_none());

    // Turning it on records wanted time; a brief false tick during a staggered
    // multi-window reload does not drop the worker until RELEASE elapses.
    assert!(service.poll(win, true, Vec::new(), t0).is_empty());
    assert_eq!(service.wanted, Some(t0));
    assert!(
        service
            .poll(win, false, Vec::new(), t0 + Duration::from_millis(200))
            .is_empty()
    );
    assert_eq!(service.wanted, Some(t0));

    assert!(
        service
            .poll(win, false, Vec::new(), t0 + RELEASE)
            .is_empty()
    );
    assert!(service.wanted.is_none());
    assert!(service.windows.is_empty());
}

#[test]
fn windows_preserve_each_others_busy_checkouts_and_drop_closed_windows() {
    let mut service = AutoPullService::default();
    let win_a = EntityId::from(1_u64);
    let win_b = EntityId::from(2_u64);
    let t0 = Instant::now();

    // Window A reports checkout busy (e.g., running a manual Git action).
    service.windows.insert(
        win_a,
        WindowReport {
            enabled: true,
            checkouts: vec![checkout("/repo/.git", "main", "/repo", true)],
            seen: t0,
        },
    );
    // Window B later reports the same checkout as idle.
    service.windows.insert(
        win_b,
        WindowReport {
            enabled: true,
            checkouts: vec![checkout("/repo/.git", "main", "/repo", false)],
            seen: t0 + Duration::from_millis(50),
        },
    );

    // Combined list keeps Window A's busy checkout alongside Window B's.
    let combined = service.combined_checkouts();
    assert!(
        combined.iter().any(|c| c.busy
            && c.input.branch == "main"
            && c.input.checkout.as_deref() == Some("/repo")),
        "Window B's idle report must not erase Window A's busy checkout"
    );

    // Once Window A closes and RELEASE elapses, only Window B's idle report remains.
    let t1 = t0 + RELEASE + Duration::from_millis(10);
    service.windows.insert(
        win_b,
        WindowReport {
            enabled: true,
            checkouts: vec![checkout("/repo/.git", "main", "/repo", false)],
            seen: t1,
        },
    );
    service
        .windows
        .retain(|_, report| t1.saturating_duration_since(report.seen) < RELEASE);
    assert_eq!(service.windows.len(), 1);
    assert!(!service.combined_checkouts().iter().any(|c| c.busy));
}
