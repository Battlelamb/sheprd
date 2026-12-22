use super::*;

#[test]
fn only_a_pending_check_holds_close_and_risky_reports_warn() {
    let snapshot = crate::sidebar::layout_tests::snapshot(7);
    let target = WorkspaceTarget::new(&snapshot, &snapshot.workspaces[3]);
    let mut check = CloseCheck::fixture(&snapshot, &target, None);
    assert!(!check.ready());
    for report in [
        Report {
            dirty: true,
            ..Report::default()
        },
        Report {
            unpushed: true,
            ..Report::default()
        },
        Report {
            unknown: true,
            ..Report::default()
        },
    ] {
        assert!(report.warns());
        check.report = Some(report);
        // Pressing Close is the consent, as for deleting a worktree.
        assert!(check.ready());
    }
    check.report = Some(Report::default());
    assert!(check.ready());
    assert!(check.report.as_ref().is_some_and(|report| !report.warns()));
}

#[test]
fn changed_sibling_checkout_invalidates_group_consent() {
    let mut snapshot = crate::sidebar::layout_tests::snapshot(7);
    let target = WorkspaceTarget::new(&snapshot, &snapshot.workspaces[3]);
    let check = CloseCheck::fixture(&snapshot, &target, Some(Report::default()));
    assert!(check.current(&snapshot, &target));
    snapshot.workspaces[4].branch = Some("replacement".into());
    assert!(!check.current(&snapshot, &target));
}

#[test]
fn disconnected_worker_warns_and_drop_cancels() {
    let snapshot = crate::sidebar::layout_tests::snapshot(7);
    let target = WorkspaceTarget::new(&snapshot, &snapshot.workspaces[3]);
    let mut check = CloseCheck::fixture(&snapshot, &target, None);
    assert!(check.poll());
    assert!(check.report.as_ref().is_some_and(|report| report.unknown));
    assert!(check.ready());
    let cancelled = check.cancelled.clone();
    drop(check);
    assert!(cancelled.load(Ordering::Relaxed));
}
