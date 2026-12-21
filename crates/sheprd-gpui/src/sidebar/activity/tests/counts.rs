use super::*;
use crate::{orchestrator::Provider, sidebar::activity::counts::Counts};
use std::collections::HashSet;

#[test]
fn beads_count_as_tasks_as_well_as_issues_once() {
    let mut bead = item("hg-1", "A task");
    bead.key.source.provider = Provider::Beads;
    let mut done = item("hg-2", "Finished");
    done.key.source.provider = Provider::Beads;
    done.state = "closed".into();
    let items = [bead, done, item("1", "An issue")];
    let mut counts = Counts::default();
    let mut seen = HashSet::new();
    counts.add(&mut seen, &items);
    counts.add(&mut seen, &items);
    assert_eq!(counts.of(ActivityPanel::Tasks), Some(1));
    assert_eq!(counts.of(ActivityPanel::Issues), Some(2));
}

#[test]
fn counts_open_pull_requests_and_open_issues_once() {
    let mut closed = item("3", "Closed issue");
    closed.state = "closed".into();
    let mut pull = item("pr/4", "Open pull request");
    pull.pull_request = Some(pull_request(4));
    let mut merged = item("pr/5", "Merged pull request");
    merged.pull_request = Some(pull_request(5));
    merged.state = "merged".into();
    let items = [
        item("1", "Open"),
        item("2", "Also open"),
        closed,
        pull,
        merged,
    ];
    let mut counts = Counts::default();
    let mut seen = HashSet::new();
    counts.add(&mut seen, &items);
    // The same repository in a second workspace's view counts once.
    counts.add(&mut seen, &items);
    assert_eq!(counts.of(ActivityPanel::PullRequests), Some(1));
    assert_eq!(counts.of(ActivityPanel::Issues), Some(2));
    assert_eq!(counts.of(ActivityPanel::Workspaces), None);
    assert_eq!(counts.of(ActivityPanel::Usage), None);
}

#[gpui::test]
fn a_count_turned_off_leaves_its_icon_without_a_bubble(cx: &mut gpui::TestAppContext) {
    use super::sections::{local, show};
    let repositories = tempfile::tempdir().unwrap();
    for folder in ["worktrees", "other"] {
        gix::init(repositories.path().join(folder)).unwrap();
    }
    let (view, cx) = local(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.prepare_orchestrator_projects_for_tests(repositories.path(), cx);
        });
    });
    show(&view, cx, ActivityPanel::Issues);
    cx.update(|_, cx| {
        let window = view.read(cx);
        let id = window.activity.section_view.unwrap();
        let listing = window.orchestrators[&id].view().clone();
        listing.update(cx, |listing, _| {
            let mut pull = item("pr/2", "A pull request");
            pull.pull_request = Some(pull_request(2));
            listing.repo_mut().snapshot.items =
                std::sync::Arc::new(vec![item("1", "An issue"), pull]);
        });
    });
    let mut bubbles = |pull_requests: bool, issues: bool| {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.config.sidebar_style.pull_requests_count = pull_requests;
                view.config.sidebar_style.issues_count = issues;
                cx.notify();
            });
            window.refresh();
            crate::sidebar::layout_tests::full_draw(window, cx).clear(cx);
        });
        for icon in ["activity-pull-requests", "activity-issues"] {
            assert!(cx.debug_bounds(icon).is_some(), "{icon}");
        }
        (
            cx.debug_bounds("activity-pull-requests-bubble").is_some(),
            cx.debug_bounds("activity-issues-bubble").is_some(),
        )
    };
    assert_eq!(bubbles(true, true), (true, true));
    assert_eq!(bubbles(false, true), (false, true));
    assert_eq!(bubbles(true, false), (true, false));
    assert_eq!(bubbles(false, false), (false, false));
}
