use super::*;

/// The shared text, written with the app's own catalog.
#[test]
fn title_names_the_agent_and_what_it_wants() {
    assert_eq!(
        text::title(News::NeedsYou, "Claude", &Messages),
        "\u{2068}Claude\u{2069} needs you"
    );
    assert_eq!(
        text::title(News::Finished, "Codex", &Messages),
        "\u{2068}Codex\u{2069} finished"
    );
}

fn posted(system: bool, finished: bool, kind: News) -> Vec<String> {
    let mut cx = gpui::TestAppContext::single();
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| super::super::install_registry(cx));
    let terminal = TerminalId::new("t-7").unwrap();
    cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<SheprdWindow>().unwrap();
        view.update(cx, |view, cx| {
            view.config.notifications.enabled = !system;
            view.config.notifications.system = system;
            view.config.notifications.finished = finished;
            view.post_core_notification(MainWindow::Root(handle), &terminal, kind, cx);
        });
    });
    cx.run_until_parked();
    cx.shown_system_notifications()
        .into_iter()
        .map(|shown| format!("{}|{}|{}", shown.tag, shown.title, shown.body))
        .collect()
}

#[test]
fn a_herdr_2_agent_posts_only_with_system_delivery() {
    assert_eq!(
        posted(true, true, News::NeedsYou),
        ["herdr-core:t-7|\u{2068}Agent\u{2069} needs you|"]
    );
    assert!(posted(false, true, News::NeedsYou).is_empty());
    // Finished notices can be turned off on their own.
    assert!(posted(true, false, News::Finished).is_empty());
    assert_eq!(posted(true, true, News::Finished).len(), 1);
}

#[test]
fn a_click_on_a_herdr_2_notification_is_routed_to_its_window() {
    let mut cx = gpui::TestAppContext::single();
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| super::super::install_registry(cx));
    let terminal = TerminalId::new("t-8").unwrap();
    cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<SheprdWindow>().unwrap();
        view.update(cx, |view, cx| {
            view.config.notifications.enabled = false;
            view.config.notifications.system = true;
            view.post_core_notification(MainWindow::Root(handle), &terminal, News::Finished, cx);
        });
    });
    // The click goes to the agent's terminal, not a Herdr 1 notice.
    cx.update(|_, cx| {
        let registry = cx.global::<Registry>();
        let posted = registry.find("herdr-core:t-8").unwrap();
        assert!(matches!(&posted.target, Target::Core(id) if *id == terminal));
        // An agent the app never posted about, as the daemon's are, waits
        // while the window has yet to list its agents.
        assert!(super::super::open("herdr-core:t-9", cx));
        // A link anyone can open names no agent without the daemon's
        // signature, however well its tag guesses one.
        assert!(!super::super::open_link("herdr-core:t-9", cx));
        assert!(!super::super::open_link("herdr-core:t-9~0123", cx));
    });
    // A click on it with no tab holding the agent leaves the window as is.
    cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag: "herdr-core:t-8".into(),
        action_id: None,
    });
    cx.run_until_parked();
}

#[test]
fn a_banner_names_the_agent_another_window_holds() {
    use sheprd_backend::{AgentStatus, Process, RunState, TerminalInfo};
    let mut cx = gpui::TestAppContext::single();
    let terminal = TerminalId::new("t5").unwrap();
    let info = TerminalInfo {
        agent: AgentStatus::Blocked,
        cwd: None,
        foreground: Some(Process {
            argv: vec!["claude".into()],
            name: "claude".into(),
            pid: 9,
        }),
        id: terminal.clone(),
        labels: Default::default(),
        name: None,
        reporter: None,
        state: RunState::Running,
        title: Some("Fix the login".into()),
    };
    let holder = cx.add_window(crate::sidebar::layout_tests::fixture_window);
    holder
        .update(&mut cx, |view, _, _| {
            view.core_terminals.show_for_test(
                crate::browser::TabId::test(2),
                crate::core_terminals::panes::Panes::single(terminal.clone()),
                false,
                vec![info],
            );
        })
        .unwrap();
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| super::super::install_registry(cx));
    cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<SheprdWindow>().unwrap();
        view.update(cx, |view, cx| {
            view.config.notifications.enabled = false;
            view.config.notifications.system = true;
            view.post_core_notification(MainWindow::Root(handle), &terminal, News::NeedsYou, cx);
        });
    });
    let shown = cx.shown_system_notifications();
    let [shown] = shown.as_slice() else {
        panic!("expected one notification: {shown:?}");
    };
    assert_eq!(shown.title, "\u{2068}claude\u{2069} needs you");
    assert!(shown.body.starts_with("Fix the login"), "{}", shown.body);
    // A click goes to the window holding it.
    cx.update(|_, cx| assert!(super::super::open("herdr-core:t5", cx)));
}

#[test]
fn a_finished_banner_leads_with_the_task() {
    let mut cx = gpui::TestAppContext::single();
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| super::super::install_registry(cx));
    let terminal = TerminalId::new("t-6").unwrap();
    cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<SheprdWindow>().unwrap();
        view.update(cx, |view, cx| {
            view.config.notifications.enabled = false;
            view.config.notifications.system = true;
            view.post_core_notification(MainWindow::Root(handle), &terminal, News::Finished, cx);
        });
    });
    let shown = cx.shown_system_notifications();
    let [shown] = shown.as_slice() else {
        panic!("expected one notification: {shown:?}");
    };
    // No task known: the agent leads, and no buttons without a request.
    assert_eq!(shown.title, "\u{2068}Agent\u{2069} finished");
    assert!(shown.actions.is_empty());
}

#[test]
fn a_button_whose_request_is_gone_opens_the_chat_and_answers_once() {
    let mut cx = gpui::TestAppContext::single();
    let (view, cx) = cx.add_window_view(crate::sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| super::super::install_registry(cx));
    let terminal = TerminalId::new("t-4").unwrap();
    cx.update(|window, cx| {
        let handle = window.window_handle().downcast::<SheprdWindow>().unwrap();
        view.update(cx, |view, cx| {
            view.config.notifications.enabled = false;
            view.config.notifications.system = true;
            view.post_core_notification(MainWindow::Root(handle), &terminal, News::NeedsYou, cx);
        });
    });
    // A request the window's chats no longer wait on, as after an answer
    // given in the chat itself.
    cx.update(|_, cx| {
        let posted = cx
            .global_mut::<Registry>()
            .posted
            .iter_mut()
            .find(|posted| posted.tag == "herdr-core:t-4")
            .unwrap();
        posted.request = Some(answers::Request {
            nonce: 9,
            chat: "core:t-4".into(),
            target: crate::chat::Target {
                endpoint: sheprd_chat_protocol::EndpointId::random(),
                existing: None,
                pane_id: "core:t-4".into(),
                route: crate::chat::Route::Local,
                surface: crate::chat::Surface::Herdr,
            },
            epoch: uuid::Uuid::nil(),
            permission: sheprd_chat_protocol::PermissionId(1),
            answers: vec![answers::Answer {
                label: "Allow".into(),
                command: sheprd_chat_protocol::Command::Cancel,
            }],
        });
    });
    // A press on a banner this one replaced names another request: it
    // opens the agent and leaves this request's buttons working.
    cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag: "herdr-core:t-4".into(),
        action_id: Some("answer:8:0".into()),
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let posted = cx.global::<Registry>().find("herdr-core:t-4").unwrap();
        assert!(posted.request.is_some(), "a stale press answers nothing");
    });
    // Nothing is sent: the press falls back to opening the agent.
    cx.simulate_system_notification_response(gpui::SystemNotificationResponse {
        tag: "herdr-core:t-4".into(),
        action_id: Some("answer:9:0".into()),
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let posted = cx.global::<Registry>().find("herdr-core:t-4").unwrap();
        assert!(posted.request.is_none(), "a banner answers once");
    });
}
