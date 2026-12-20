use super::*;
use crate::chat::Program;
use sheprd_chat_protocol::Agent;

fn chats(actions: &[Action]) -> Vec<Agent> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Chat(agent) => Some(*agent),
            _ => None,
        })
        .collect()
}

/// The window's daemon as this user's own, local one.
fn local(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    view.update(cx, |view, _| {
        view.config.features.acp_chats = true;
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
        view.live.local_daemon_peer = true;
        view.live.status = crate::state::ConnectionStatus::Connected;
    });
}

/// Records the host's installed agents as `herdr-acp agents` answered.
fn installed(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext, agents: &[Agent]) {
    view.update(cx, |view, _| {
        let id = view.endpoints[0].id.clone();
        view.chats.agents.record(&id, agents.to_vec());
    });
}

#[gpui::test]
fn the_menu_offers_a_chat_per_installed_agent(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    local(&view, cx);
    let group = groups(&view, cx)[0];
    view.update(cx, |view, _| view.chats.program = Program::Missing);
    installed(&view, cx, Agent::ALL);
    assert!(chats(&actions(&view, cx, group)).is_empty());
    view.update(cx, |view, _| {
        view.chats.program = Program::Found("/opt/herdr-acp".into());
    });
    installed(&view, cx, &[Agent::Copilot, Agent::Opencode]);
    assert_eq!(
        chats(&actions(&view, cx, group)),
        [Agent::Copilot, Agent::Opencode]
    );
    installed(&view, cx, Agent::ALL);
    let listed = actions(&view, cx, group);
    assert_eq!(chats(&listed), Agent::ALL);
    let first = listed
        .iter()
        .position(|action| matches!(action, Action::Chat(_)))
        .unwrap();
    // After the tabs to open, under a heading of their own.
    assert!(listed[..first].iter().all(|action| action.section() == 0));
    let row = &listed[first];
    assert_eq!(row.label(), Agent::ALL[0].display_name());
    assert_eq!(row.heading().as_deref(), Some("New Chat"));
    assert_eq!(
        row.icon(),
        Some(crate::icons::AgentIcon::from_identity(Some(Agent::ALL[0].name())).path())
    );
    assert_eq!(child_index(&listed, first), first + 1);
}

#[gpui::test]
fn an_ssh_host_offers_the_agents_it_has_once_it_answered(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let group = groups(&view, cx)[0];
    view.update(cx, |view, _| {
        view.config.features.acp_chats = true;
        view.chats.program = Program::Missing;
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Ssh {
            target: "host".into(),
            session: "default".into(),
        };
        view.live.status = crate::state::ConnectionStatus::Connected;
    });
    assert!(
        chats(&actions(&view, cx, group)).is_empty(),
        "not asked yet"
    );
    installed(&view, cx, &[Agent::Claude]);
    assert_eq!(chats(&actions(&view, cx, group)), [Agent::Claude]);
}

#[gpui::test]
fn chat_agents_filter_applies_to_local_only_and_remote_hosts_list_their_own(
    cx: &mut TestAppContext,
) {
    let (view, cx) = window(cx);
    let group = groups(&view, cx)[0];
    local(&view, cx);
    view.update(cx, |view, _| {
        view.chats.program = Program::Found("/opt/herdr-acp".into());
        view.config.chat.agents = crate::config::ChatAgents::only(&[Agent::Pi]);
    });
    installed(&view, cx, &[Agent::Claude, Agent::Codex, Agent::Pi]);
    assert_eq!(
        chats(&actions(&view, cx, group)),
        [Agent::Pi],
        "local endpoint respects [chat] agents"
    );

    // Switching to an SSH remote host ignores the local filter and offers
    // every agent installed on that remote host.
    view.update(cx, |view, _| {
        view.endpoints[0].id = "remote-a".into();
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Ssh {
            target: "host-a".into(),
            session: "default".into(),
        };
        view.live.local_daemon_peer = false;
        view.live.status = crate::state::ConnectionStatus::Connected;
    });
    installed(&view, cx, &[Agent::Claude, Agent::Codex]);
    assert_eq!(
        chats(&actions(&view, cx, group)),
        [Agent::Claude, Agent::Codex],
        "remote host A offers its own agents without local filtering"
    );

    // Another remote host offers its own distinct set of installed agents.
    view.update(cx, |view, _| {
        view.endpoints[0].id = "remote-b".into();
        view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Ssh {
            target: "host-b".into(),
            session: "default".into(),
        };
    });
    installed(&view, cx, &[Agent::Gemini, Agent::Opencode]);
    assert_eq!(
        chats(&actions(&view, cx, group)),
        [Agent::Gemini, Agent::Opencode],
        "remote host B offers its own distinct agents"
    );

    // Adding a per-host filter for host-b narrows only host-b.
    view.update(cx, |view, _| {
        view.config.chat.host_agents.insert(
            "ssh:host-b".into(),
            crate::config::ChatAgents::only(&[Agent::Opencode]),
        );
    });
    assert_eq!(
        chats(&actions(&view, cx, group)),
        [Agent::Opencode],
        "host-b respects its own [chat.host_agents] entry"
    );
}

#[test]
fn each_headed_section_adds_one_child_before_its_rows() {
    let actions = [
        Action::NewBrowserTab,
        Action::Chat(Agent::Claude),
        Action::Chat(Agent::Codex),
        Action::Port {
            number: 3000,
            process: "node".into(),
            link: Link::Page(crate::browser::WebUrl::try_from("http://localhost:3000/").unwrap()),
        },
        Action::Split,
    ];
    assert_eq!(child_index(&actions, 0), 0);
    assert_eq!(child_index(&actions, 1), 2);
    assert_eq!(child_index(&actions, 2), 3);
    assert_eq!(child_index(&actions, 3), 5);
    assert_eq!(child_index(&actions, 4), 6);
}

#[gpui::test]
fn sidebar_new_offers_backends_and_starts_only_the_selected_chat(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    local(&view, cx);
    installed(&view, cx, &[Agent::Codex]);
    view.update(cx, |view, _| {
        view.core_terminals.pause_spawns_for_test();
        view.config.terminal_backend = sheprd_backend::TerminalBackend::Herdr;
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    draw(cx);
    let new_btn = cx.debug_bounds("sidebar-new-space").unwrap();
    cx.simulate_click(new_btn.center(), Modifiers::none());
    draw(cx);
    assert!(cx.debug_bounds("new-space-modal").is_some());
    // Expand the compact backend picker to verify available backends on Local.
    let backend_btn = cx.debug_bounds("new-space-backend").unwrap();
    cx.simulate_click(backend_btn.center(), Modifiers::none());
    draw(cx);
    assert!(cx.debug_bounds("new-space-backend-herdr-core").is_some());
    assert!(cx.debug_bounds("new-space-backend-sheprd").is_some());
    assert!(cx.debug_bounds("new-space-backend-t3code").is_some());
    assert_eq!(
        cx.debug_bounds("new-space-backend-tmux").is_some(),
        cfg!(feature = "tmux")
    );
    // No Herdr 1 connection handle in this fixture.
    assert!(cx.debug_bounds("new-space-backend-herdr").is_none());
    let agent_tile = cx.debug_bounds("new-space-agent-codex").unwrap();
    cx.simulate_click(agent_tile.center(), Modifiers::none());
    draw(cx);
    let launch_btn = cx.debug_bounds("new-space-launch").unwrap();
    cx.simulate_click(launch_btn.center(), Modifiers::none());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            use sheprd_backend::{
                AgentStatus, Process, RunState, TerminalBackend, TerminalId, TerminalInfo,
            };
            assert!(view.menu.page.is_none());
            let id = view.kept_in_front().unwrap().to_owned();
            let scope = crate::browser::scope(&view.endpoints[0]);
            assert_eq!(
                view.pending_workspace_backend(&scope, &id),
                Some(TerminalBackend::Core)
            );
            assert_eq!(view.config.terminal_backend, TerminalBackend::Herdr);
            assert!(view.flash.is_some());
            let (_, spawn) = view.core_terminals.last_wanted_for_test().unwrap();
            assert_eq!(spawn.argv.last().unwrap(), "codex");
            let token = spawn.labels[sheprd_chat_protocol::TOKEN].clone();
            // Complete the queued launch with the same label the helper received.
            let info = TerminalInfo {
                agent: AgentStatus::Unknown,
                cwd: spawn.cwd.clone(),
                foreground: Some(Process {
                    name: "sheprd-acp".into(),
                    pid: 42,
                    argv: spawn.argv.clone(),
                }),
                id: TerminalId::new("t-new-chat").unwrap(),
                labels: spawn.labels.clone(),
                name: None,
                reporter: None,
                state: RunState::Running,
                title: None,
            };
            view.finish_wanted_for_test(Ok(info), window, cx);
            assert!(view.pop_wanted_tab_for_test().is_none());
            assert_eq!(view.kept_in_front(), Some(id.as_str()));
            let (tab, terminal) = view.shown_core_pane(cx).unwrap();
            assert_eq!(terminal.as_str(), "t-new-chat");
            assert_eq!(cx.global::<Store>().get(tab).unwrap().workspace_id, id);
            let (_, chat) = view
                .core_terminals
                .routed_chat_terminals()
                .find(|(_, info)| info.id == terminal)
                .unwrap();
            assert_eq!(
                sheprd_core_client::convert::chat_endpoint(chat)
                    .unwrap()
                    .to_string(),
                token
            );
        });
    });
}

#[gpui::test]
fn host_row_plus_and_top_plus_preselect_the_right_host(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    local(&view, cx);
    installed(&view, cx, &[Agent::Codex]);
    view.update(cx, |view, _| {
        view.chats.program = Program::Found("/opt/sheprd-acp".into());
        let mut remote = crate::endpoint::Endpoint::new(
            "ssh:studio".into(),
            "studio".into(),
            sheprd_client::ConnectTarget::Ssh {
                target: "me@studio".into(),
                session: "default".into(),
            },
            true,
        );
        remote.live.snapshot = view.live.snapshot.clone();
        view.endpoints[0].collapsed = true;
        view.endpoints.push(remote);
        view.selected_endpoint = 0;
    });
    cx.simulate_resize(size(px(1200.), px(800.)));
    draw(cx);

    // Top + beside Search auto-selects the currently selected host (Local).
    let top_plus = cx.debug_bounds("sidebar-new-space").unwrap();
    cx.simulate_click(top_plus.center(), Modifiers::none());
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.menu.page, Some(Page::NewSpace));
        assert_eq!(view.new_space_target_host(), Some("local"));
        assert!(view.new_space_top_button_open());
    });
    cx.simulate_keystrokes("escape");
    draw(cx);
    view.read_with(cx, |view, _| assert!(view.menu.page.is_none()));

    // Host row + on "studio" opens the same modal pre-selected to "studio".
    let host_plus = cx.debug_bounds("host-new-ssh:studio").unwrap();
    cx.simulate_click(host_plus.center(), Modifiers::none());
    draw(cx);
    view.read_with(cx, |view, _| {
        assert_eq!(view.menu.page, Some(Page::NewSpace));
        assert_eq!(view.new_space_target_host(), Some("ssh:studio"));
        assert!(!view.new_space_top_button_open());
    });
    assert!(cx.debug_bounds("new-space-host-ssh:studio").is_some());
}

#[gpui::test]
fn a_failed_first_chat_removes_the_empty_space_and_reports_the_error(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    local(&view, cx);
    installed(&view, cx, &[Agent::Codex]);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.core_terminals.pause_spawns_for_test();
            view.config.terminal_backend = sheprd_backend::TerminalBackend::Core;
            view.chats.program = Program::Found("/opt/sheprd-acp".into());
            view.open_new_space_modal(None, window, cx);
            view.submit_new_space(window, cx);
            let id = view.kept_in_front().unwrap().to_owned();
            assert!(view.flash.as_ref().unwrap().0.text.contains("Codex"));
            view.finish_wanted_for_test(
                Err(sheprd_core_client::Error::Refused {
                    method: sheprd_core_client::Method::TerminalRun,
                    kind: Some("spawn_failed".into()),
                    message: "not executable".into(),
                }),
                window,
                cx,
            );
            assert!(!view.is_kept_workspace(&id));
            assert!(view.pop_wanted_tab_for_test().is_none());
            assert!(
                view.flash
                    .as_ref()
                    .unwrap()
                    .0
                    .text
                    .contains("not executable")
            );
        })
    });
}
