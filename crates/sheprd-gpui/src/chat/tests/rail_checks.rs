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

    // Failed first: Windows (timed out), the gate, then Android, running.
    for index in 0..3 {
        let selector = Box::leak(format!("chat-rail-check-{index}").into_boxed_str());
        assert!(cx.debug_bounds(selector).is_some(), "{selector} is listed");
    }
    assert!(
        cx.debug_bounds("chat-rail-check-3").is_none(),
        "passed checks are counted"
    );
    // A failure only opens on a click, even the first one.
    assert!(cx.debug_bounds("chat-rail-check-log-0").is_none());
    assert!(cx.debug_bounds("chat-rail-check-fix-0").is_none());
    let first = cx.debug_bounds("chat-rail-check-0").unwrap();
    cx.simulate_click(first.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-check-log-0").is_some());
    assert!(cx.debug_bounds("chat-rail-check-fix-0").is_some());
    assert!(
        cx.debug_bounds("chat-rail-check-fix-1").is_none(),
        "the gate starts closed"
    );

    // A click closes the first and opens the gate.
    let first = cx.debug_bounds("chat-rail-check-0").unwrap();
    cx.simulate_click(first.center(), Modifiers::default());
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-rail-check-fix-0").is_none());
    let gate = cx.debug_bounds("chat-rail-check-1").unwrap();
    cx.simulate_click(gate.center(), Modifiers::default());
    poll(&view, &program, cx);
    let fix = cx
        .debug_bounds("chat-rail-check-fix-1")
        .expect("the gate opened");

    cx.simulate_click(fix.center(), Modifiers::default());
    poll(&view, &program, cx);
    let draft = view.read_with(cx, |window, cx| {
        let pane = window.chats.panes().next().unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_string()
    });
    assert!(draft.contains("\"CI gate\" failed"), "{draft}");
    assert!(draft.contains("at step \"Require all jobs\""), "{draft}");
}
