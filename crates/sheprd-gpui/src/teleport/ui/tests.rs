//! A Teleport dialog at each stage, with what the stage shows as data.
use super::*;
use crate::teleport::{
    Host, Keeping, Landed, Node, Repository, SourceState, TabPlan, launch::Work,
};
use core::prelude::v1::test;
use sheprd_client::ConnectTarget;

mod arrival;
mod closing;
mod en_xa;
mod kept;
mod keyboard;
mod opening;

fn place(label: &str) -> Place {
    Place {
        endpoint_id: label.into(),
        label: label.into(),
        host: Host::new(&ConnectTarget::Local).unwrap(),
    }
}

fn source() -> Source {
    Source {
        place: place("laptop"),
        workspace_id: "w1".into(),
        keeping: Keeping::Herdr1,
        custom_label: None,
        repo_key: "repo".into(),
        repo_label: "herdr".into(),
        branch: Some("feature".into()),
        tab_labels: Default::default(),
        core_tabs: Vec::new(),
        terminals: TerminalBackend::Herdr,
    }
}

fn candidate() -> Candidate {
    Candidate {
        place: place("buildbox"),
        destination: job::Destination::Open {
            repository: Repository {
                key: "repo".into(),
                label: "herdr".into(),
                workspace_id: "w9".into(),
            },
            reason: MatchReason::Name,
        },
        origin: None,
        lands_in: Keeper::Herdr1,
    }
}

fn review(github: GitHubAccess) -> Review {
    let pane = |id: &str, action: Action| job::PanePlan {
        binding: None,
        pane_id: id.into(),
        cwd: None,
        work: Work::Shell,
        action,
    };
    Review {
        checkout: "/src/herdr".into(),
        branch: "feature".into(),
        state: SourceState {
            branch: Some("feature".into()),
            head: "abc".into(),
            unpushed: 1,
            changed: 2,
            untracked: 3,
        },
        tabs: vec![
            TabPlan {
                generation: TerminalBackend::Herdr,
                into: TerminalBackend::Core,
                label: None,
                tree: Node::Pane("p1".into()),
                panes: vec![
                    pane("p1", Action::Shell),
                    pane("p2", Action::Run(vec!["cargo".into(), "test".into()])),
                ],
            },
            TabPlan {
                generation: TerminalBackend::Herdr,
                into: TerminalBackend::Herdr,
                label: Some("agents".into()),
                tree: Node::Pane("p3".into()),
                panes: vec![pane("p3", Action::Missing("aider".into()))],
            },
        ],
        reason: Some(MatchReason::Name),
        github,
        ignored: Default::default(),
    }
}

/// The dialog in each stage it shows.
pub(super) fn stages() -> Vec<(&'static str, Teleport)> {
    let at = |stage: Stage| {
        let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
        teleport.stage = stage;
        teleport
    };
    let mut choosing = Teleport::start(source(), "feature".into(), Vec::new());
    choosing.hosts = vec![
        HostRepositories {
            place: place("buildbox"),
            repositories: Some(Vec::new()),
            retired: Vec::new(),
            lands_in: Keeper::Herdr1,
        },
        HostRepositories {
            place: place("nas"),
            repositories: None,
            retired: Vec::new(),
            lands_in: Keeper::Herdr1,
        },
    ];
    let mut other = candidate();
    if let job::Destination::Open { repository, .. } = &mut other.destination {
        repository.key = "other".into();
    }
    vec![
        ("projects", at(Stage::Projects(vec![candidate(), other]))),
        ("ignored files", with_files()),
        ("no hosts", at(Stage::Choosing)),
        ("choosing", choosing),
        ("reviewing", at(Stage::Reviewing(place("buildbox")))),
        (
            "ready, with a token",
            at(Stage::Ready(
                candidate(),
                Box::new(review(GitHubAccess::Token)),
            )),
        ),
        (
            "ready, without GitHub",
            at(Stage::Ready(
                candidate(),
                Box::new(review(GitHubAccess::Unavailable)),
            )),
        ),
        ("starting", at(Stage::Moving(candidate(), None))),
        ("moving", at(Stage::Moving(candidate(), Some(Step::Fetch)))),
    ]
}

/// The host and worktree names the stages show.
pub(super) const DATA: &[&str] = &[
    "laptop", "buildbox", "nas", "feature", "herdr", "repo", "other", ".env",
];

fn with_files() -> Teleport {
    let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
    let mut review = review(GitHubAccess::Direct);
    review.ignored = serde_json::from_str(
        r#"{"files":[{"path":".env","size":42,"stamp":[1,2,3,4]}],"truncated":false}"#,
    )
    .unwrap();
    teleport.stage = Stage::Ready(candidate(), Box::new(review));
    teleport.scan = Scan::Ready;
    teleport
}

#[gpui::test]
fn ignored_files_take_an_explicit_choice_and_confirmation(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.simulate_resize(size(px(1200.), px(900.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.page = Some(Page::Teleport);
            view.teleport = Some(with_files());
            window.focus(&view.menu.focus, cx);
            cx.notify();
        })
    });
    cx.run_until_parked();
    let file = cx.debug_bounds("teleport-file-0").unwrap();
    cx.update(|_, cx| assert!(!view.read(cx).teleport.as_ref().unwrap().includes_files()));
    cx.simulate_click(file.center(), Modifiers::default());
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| {
        let teleport = view.read(cx).teleport.as_ref().unwrap();
        assert!(teleport.includes_files());
        assert!(!teleport.moving());
    });
}

#[test]
fn a_failed_scan_does_not_block_a_normal_move() {
    let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
    teleport.stage = Stage::Ready(candidate(), Box::new(review(GitHubAccess::Direct)));
    teleport.scan = Scan::Pending;
    assert!(!teleport.can_confirm());
    assert!(teleport.poll().0);
    assert!(matches!(teleport.scan, Scan::Failed(_)));
    assert!(teleport.can_confirm());
    assert!(!teleport.includes_files());
}

#[test]
fn changing_hosts_discards_file_approval_and_late_results() {
    let mut teleport = with_files();
    let Stage::Ready(_, review) = &mut teleport.stage else {
        unreachable!()
    };
    review.ignored.toggle(0);
    assert!(teleport.needs_focus());
    let (sender, events) = mpsc::channel();
    teleport.events = events;
    teleport.choose_again();
    assert!(!teleport.includes_files());
    assert!(matches!(teleport.scan, Scan::Idle));
    assert!(sender.send(Event::Scanned(Ok(Default::default()))).is_err());
    assert!(matches!(teleport.stage, Stage::Choosing));
    assert!(teleport.selected.is_none());
}

#[test]
fn multiple_projects_require_a_new_selection() {
    let mut teleport = Teleport::start(source(), "feature".into(), Vec::new());
    teleport.selected = Some(1);
    teleport.stage = Stage::Reviewing(place("buildbox"));
    let (sender, receiver) = mpsc::channel();
    teleport.events = receiver;
    sender
        .send(Event::Projects(vec![candidate(), candidate()]))
        .unwrap();
    assert!(teleport.poll().0);
    assert!(teleport.selected.is_none());
    teleport.review();
    assert!(matches!(teleport.stage, Stage::Projects(_)));
    assert!(!teleport.can_confirm());
}
