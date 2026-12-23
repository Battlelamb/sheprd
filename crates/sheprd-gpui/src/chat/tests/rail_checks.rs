//! A pull request's CI in the rail: failed and running checks with the step
//! each stopped on, a click opening or closing a check, and Fix drafting
//! a prompt in the composer.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use gpui::{Modifiers, TestAppContext};
use sheprd_chat_protocol::{PullRequest, PullRequestAction};
use sheprd_client::ConnectTarget;

const URL: &str = "https://github.com/sheprd-labs/herdr-gpui/pull/1446";

#[gpui::test]
fn failed_checks_show_their_steps_and_draft_a_fix(cx: &mut TestAppContext) {
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    // A repository the chat's workspace is a checkout of, so its branch's
    // pull request can be known.
    view.update(cx, |view, _| {
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        let tree = snapshot.workspaces[0].worktree.as_mut().unwrap();
        tree.key = crate::sidebar::layout_tests::REPO_KEY.into();
    });
    let program = Program::new();
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Pushed it.")];
    let mut pull = PullRequest::parse(URL).unwrap();
    pull.actions = vec![PullRequestAction::Created];
    transcript.pull_requests = vec![pull];
    let _stream = attach_with(
        &view,
        &program,
        ServerMessage::Snapshot {
            cursor: cursor(1, 0),
            transcript: Box::new(transcript),
        },
        cx,
    );
    // The chat's branch's own pull request is the one whose CI shows.
    view.update(cx, |window, cx| {
        let mut pr = crate::pull_request::ci_fixture().unwrap();
        pr.url = URL.into();
        window.seed_chat_own_pull_request("w1:p1", pr);
        ci_steps::seed_fixture(&mut window.ci_steps);
        cx.notify();
    });
    wait_until(|| {
        poll(&view, &program, cx);
        cx.debug_bounds("chat-rail-checks-0").is_some()
    });

    // Failed first: Windows (timed out), then the gate. Android, still
    // running, is behind one line until it is opened.
    assert!(cx.debug_bounds("chat-rail-verdict").is_some());
    assert!(cx.debug_bounds("chat-rail-checks-bar").is_some());
    assert!(cx.debug_bounds("chat-rail-check-0").is_some());
    assert!(cx.debug_bounds("chat-rail-check-1").is_some());
    assert!(cx.debug_bounds("chat-rail-check-2").is_none());
    let running = cx.debug_bounds("chat-rail-checks-running-0").unwrap();
    cx.simulate_click(running.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-check-2").is_some());
    assert!(
        cx.debug_bounds("chat-rail-check-fix-2").is_none(),
        "nothing to fix yet"
    );
    assert!(
        cx.debug_bounds("chat-rail-check-3").is_none(),
        "passed checks are counted"
    );
    // A failure only opens on a click, even the first one.
    assert!(cx.debug_bounds("chat-rail-check-log-0").is_none());
    let first = cx.debug_bounds("chat-rail-check-0").unwrap();
    cx.simulate_click(first.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-check-log-0").is_some());
    assert!(
        cx.debug_bounds("chat-rail-check-log-1").is_none(),
        "the gate starts closed"
    );

    // A click closes the first; the gate's Fix works without opening it.
    let first = cx.debug_bounds("chat-rail-check-0").unwrap();
    cx.simulate_click(first.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-check-log-0").is_none());
    let fix = cx
        .debug_bounds("chat-rail-check-fix-1")
        .expect("the gate failed");

    cx.simulate_click(fix.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(
        cx.debug_bounds("chat-rail-check-log-1").is_none(),
        "Fix does not open the check"
    );
    let draft = view.read_with(cx, |window, cx| {
        let pane = window.chats.panes().next().unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_string()
    });
    assert!(draft.contains("\"CI gate\" failed"), "{draft}");
    assert!(draft.contains("at step \"Require all jobs\""), "{draft}");

    // Reviewers show by what they decided, and only a person who asked for
    // changes can be asked again.
    view.update(cx, |window, cx| {
        let mut pr = crate::pull_request::ci_fixture().unwrap();
        pr.url = URL.into();
        pr.review_decision = crate::pull_request::ReviewDecision::ChangesRequested;
        pr.review_threads_unresolved = 2;
        window.seed_chat_own_pull_request("w1:p1", pr);
        window.rail_reviewers.seed_fixture(URL);
        cx.notify();
    });
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-reviews").is_some());
    assert!(cx.debug_bounds("chat-rail-awaited").is_some());
    assert!(cx.debug_bounds("chat-rail-review-again-0").is_some());
    assert!(cx.debug_bounds("chat-rail-review-again-1").is_none());

    // Where reviews are optional GitHub decides nothing overall; the person
    // who requested changes still shows, and those with nothing open do not.
    view.update(cx, |window, cx| {
        let mut pr = crate::pull_request::green_fixture().unwrap();
        pr.url = URL.into();
        pr.review_decision = crate::pull_request::ReviewDecision::None;
        pr.review_threads_unresolved = 0;
        window.seed_chat_own_pull_request("w1:p1", pr);
        cx.notify();
    });
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-reviews").is_some());
    assert!(cx.debug_bounds("chat-rail-review-again-0").is_some());
}
