//! Reopening a Herdr 1 chat must go through the chat launcher even when
//! the closing pane is still attached.
use super::*;
use crate::{
    SheprdWindow,
    browser::{ClosedHerdrTab, Store},
    chat::{discovery, start::PROGRAM_ENV},
    sidebar::layout_tests::fixture_window,
    window::MockPeer,
};
use gpui::TestAppContext;
use serde_json::json;
use sheprd_chat_protocol::SessionInfo;
use sheprd_client::protocol::{ClientMessage as DaemonMessage, ClientPaneInputEvent};

const SESSION: &str = "0c6f0c39-3c1e-4b7e-9a51-6d1b8e2d7f10";

fn chat(view: &mut SheprdWindow, session: &str) {
    let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
    snapshot.tabs[0].custom_label = true;
    snapshot.tabs[0].label = "Fix tests".into();
    snapshot.agents[0].tokens = vec![(
        sheprd_chat_protocol::TOKEN.into(),
        "0123456789abcdef0123456789abcdef".into(),
    )];
    let targets = discovery::targets(snapshot, Some(&Route::Local));
    view.chats.set_selected_route(Some(Route::Local));
    view.chats
        .reconcile(targets, Instant::now(), &mut |_, _, _| Err(Error::Closed));
    let pane = view.chats.pane_mut("w1:p1").unwrap();
    pane.session.receive(welcome()).unwrap();
    let mut transcript = Transcript::new("Claude");
    transcript.entries = vec![agent(1, "Ready.")];
    transcript.status = Status::Idle;
    transcript.session = Some(SessionInfo {
        restored_entries: Default::default(),
        can_steer: false,
        continued: None,
        cwd: Some("/repo/api".into()),
        id: session.into(),
        title: None,
    });
    pane.session
        .receive(ServerMessage::Snapshot {
            cursor: cursor(1, 0),
            transcript: Box::new(transcript),
        })
        .unwrap();
}

fn reopen(cx: &mut TestAppContext, session: &str) -> String {
    let mut peer = MockPeer::advertising(&["tab.close", "tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            start::local_window(view, &peer, cx);
            view.endpoints[0].request_surface_for_test();
            chat(view, session);
            view.config.confirm_close_tab = false;
            view.open_tab_close("w1:t1", window, cx);
            assert!(view.menu.page.is_none());
            let (scope, workspace) = view.browser_key().unwrap();

            // Refusing a start keeps the entry and releases the session.
            view.config.features.acp_chats = false;
            view.reopen_closed_tab(window, cx);
            assert!(!view.chat_starting());
            assert!(view.flash.is_some());
            assert!(
                cx.global::<Store>()
                    .peek_closed(&scope, &workspace)
                    .is_some()
            );

            view.config.features.acp_chats = true;
            view.reopen_closed_tab(window, cx);
            assert!(view.chat_starting());
            assert!(view.chats.resume.is_none());
            assert!(
                cx.global::<Store>()
                    .peek_closed(&scope, &workspace)
                    .is_none()
            );
        })
    });
    let close = peer.request();
    assert_eq!(close["method"], "tab.close");
    let id = close["id"].as_str().unwrap();
    peer.respond("boot-v1", id, &json!({"id": id, "result": {"type": "ok"}}));
    let request = peer.request();
    assert_eq!(request["method"], "tab.create");
    assert_eq!(request["params"]["workspace_id"], "w1");
    assert_eq!(request["params"]["cwd"], "/repo/api");
    assert_eq!(request["params"]["label"], "Fix tests");
    assert_eq!(request["params"]["env"][PROGRAM_ENV], "/opt/herdr-acp");
    let created = json!({"result":{"type":"tab_created",
        "tab":{"tab_id":"w1:t9"},"root_pane":{"pane_id":"w1:p9"}}});
    view.update(cx, |view, cx| {
        let id = request["id"].as_str().unwrap().to_owned();
        view.live.script_response = Some((id, Some(Ok(created))));
        view.poll_chat_start(cx);
    });
    for _ in 0..8 {
        if let DaemonMessage::ClientShellPaneInput { pane_id, events } = peer.receive() {
            assert_eq!(pane_id, "w1:p9");
            let [ClientPaneInputEvent::TextCommit(line), enter] = events.as_slice() else {
                panic!("expected the chat command and Enter");
            };
            assert_eq!(enter, &crate::menu::enter_key());
            return line.clone();
        }
    }
    panic!("no chat command")
}

#[gpui::test]
fn reopen_continues_the_closed_herdr_chat(cx: &mut TestAppContext) {
    let line = reopen(cx, SESSION);
    assert!(
        line.contains(&format!("--resume {SESSION} claude")),
        "{line}"
    );
}

#[gpui::test]
fn an_unsafe_session_id_reopens_as_a_fresh_chat(cx: &mut TestAppContext) {
    let line = reopen(cx, "bad; echo unsafe");
    assert!(line.contains("claude"), "{line}");
    assert!(
        !line.contains("--resume") && !line.contains("unsafe"),
        "{line}"
    );
}

#[gpui::test]
fn an_already_resumed_chat_gets_focus_instead_of_a_second_writer(cx: &mut TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            start::local_window(view, &peer, cx);
            view.endpoints[0].request_surface_for_test();
            chat(view, SESSION);
            let snapshot = view.live.snapshot.as_ref().unwrap();
            let closed = ClosedHerdrTab::capture(snapshot, "w1:t1", &view.chats).unwrap();
            view.record_closed_herdr_tab(closed, cx);

            // A different program has since loaded the same conversation.
            let pane = view.chats.pane_mut("w1:p1").unwrap();
            pane.target.endpoint = "fedcba9876543210fedcba9876543210".parse().unwrap();
            pane.target.pane_id = "w1:p2".into();
            view.reopen_closed_tab(window, cx);
            assert!(!view.chat_starting());
        })
    });
    let request = peer.request();
    assert_eq!(request["method"], "pane.focus");
    assert_eq!(request["params"]["pane_id"], "w1:p2");
}

#[gpui::test]
fn a_delayed_close_records_the_session_that_arrived_while_hidden(cx: &mut TestAppContext) {
    let peer = MockPeer::advertising(&["tab.close"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    view.update(cx, |view, cx| {
        start::local_window(view, &peer, cx);
        view.config.undo_close_tab = crate::config::UndoCloseTab {
            enabled: true,
            window: Duration::ZERO,
        };
        chat(view, "");
        // The chat is in a background tab with a neighbour to show.
        let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
        let mut tab = snapshot.tabs[0].clone();
        tab.tab_id = "w1:t2".into();
        tab.focused = false;
        snapshot.tabs.push(tab);
        snapshot.panes[0].tab_id = "w1:t2".into();
        snapshot.agents[0].tab_id = "w1:t2".into();
        let initial = ClosedHerdrTab::capture(snapshot, "w1:t2", &view.chats).unwrap();
        assert!(view.defer_tab_close(&initial, cx));
        chat(view, SESSION);
        let snapshot = view.live.snapshot.as_ref().unwrap();
        let latest = ClosedHerdrTab::capture(snapshot, "w1:t2", &view.chats).unwrap();
        assert_ne!(initial, latest);
        let (scope, workspace) = view.browser_key().unwrap();
        let mut expected = Store::default();
        expected.record_closed_herdr_tab(scope.clone(), latest);
        view.poll_undo_close(cx);
        assert!(!view.undo_waits("w1:t2"));
        assert_eq!(
            cx.global::<Store>().peek_closed(&scope, &workspace),
            expected.peek_closed(&scope, &workspace)
        );
    });
}

#[gpui::test]
fn a_rejected_tab_creation_returns_the_chat_and_releases_its_session(cx: &mut TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            start::local_window(view, &peer, cx);
            view.endpoints[0].request_surface_for_test();
            chat(view, SESSION);
            let snapshot = view.live.snapshot.as_ref().unwrap();
            let closed = ClosedHerdrTab::capture(snapshot, "w1:t1", &view.chats).unwrap();
            view.record_closed_herdr_tab(closed, cx);
            let (scope, workspace) = view.browser_key().unwrap();
            let expected = cx
                .global::<Store>()
                .peek_closed(&scope, &workspace)
                .cloned();
            view.reopen_closed_tab(window, cx);
            assert!(view.chat_starting());
            let request = peer.request();
            let id = request["id"].as_str().unwrap().to_owned();
            view.live.script_response = Some((id, Some(Err(Arc::new(crate::Error::NotConnected)))));
            view.poll_chat_start(cx);
            assert!(!view.chat_starting());
            assert!(view.flash.is_some());
            assert_eq!(
                cx.global::<Store>().peek_closed(&scope, &workspace),
                expected.as_ref()
            );
            view.reopen_closed_tab(window, cx);
            assert!(
                view.chat_starting(),
                "the failed launch still owns the session"
            );
        })
    });
}
