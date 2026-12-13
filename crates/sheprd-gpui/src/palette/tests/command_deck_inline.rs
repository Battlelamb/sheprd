//! Regression tests for Command Deck inline chat delivery, host isolation,
//! failed-send handling, live timer ticking, and narrow-width overflow bounds.

use super::*;
use crate::{
    browser::{Location, Scope, Store},
    chat::{Error as ChatError, Route, Surface, Target},
    core_terminals::{Host as CoreHost, panes::Panes},
};
use sheprd_backend::{RunState, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{
    ClientMessage, Command as ChatCommand, Cursor, EndpointId, Permission, PermissionId,
    PermissionKind, PermissionOption, Question, QuestionOption, ServerMessage, Transcript, Turn,
};
use sheprd_client::protocol::{AgentStatus, ClientShellWorktree};
use std::time::Instant;

fn attach_chat(view: &mut SheprdWindow, target: Target, transcript: Transcript) {
    let mut targets: Vec<Target> = view.chats.panes().map(|pane| pane.target.clone()).collect();
    if !targets.iter().any(|existing| existing == &target) {
        targets.push(target.clone());
    }
    let mut noop = |_: &Target, _: Option<Cursor>, _: Vec<ClientMessage>| Err(ChatError::Handshake);
    view.chats
        .reconcile_within(targets.clone(), &targets, Instant::now(), &mut noop);
    let pane = view.chats.pane_mut(&target.pane_id).unwrap();
    pane.session.begin();
    pane.session
        .receive(ServerMessage::Welcome {
            agent: transcript.agent.clone(),
            pane: Some(target.pane_id.clone()),
            version: sheprd_chat_protocol::VERSION,
        })
        .unwrap();
    pane.session
        .receive(ServerMessage::Snapshot {
            cursor: Cursor::new_epoch(),
            transcript: Box::new(transcript),
        })
        .unwrap();
}

fn queued_commands(view: &mut SheprdWindow, pane_id: &str) -> Vec<ChatCommand> {
    view.chats
        .pane_mut(pane_id)
        .unwrap()
        .session
        .resend()
        .into_iter()
        .filter_map(|msg| match msg {
            ClientMessage::Command { command, .. } => Some(command),
            _ => None,
        })
        .collect()
}

fn herdr_target(pane_id: &str) -> Target {
    Target {
        endpoint: EndpointId::random(),
        existing: None,
        pane_id: pane_id.into(),
        route: Route::Local,
        surface: Surface::Herdr,
    }
}

#[gpui::test]
fn inline_click_and_y_key_deliver_exact_answer_and_question_commands(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            // Pane w1:p1 has a pending tool permission; w2:p1 has a structured question.
            let snap = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            snap.agents[0].agent_status = AgentStatus::Blocked;

            let mut ws2 = snap.workspaces[0].clone();
            ws2.workspace_id = "w2".into();
            ws2.active_tab_id = "w2:t1".into();
            ws2.number = 2;
            ws2.label = "question-ws".into();
            snap.workspaces.push(ws2);
            let mut tab2 = snap.tabs[0].clone();
            tab2.tab_id = "w2:t1".into();
            tab2.workspace_id = "w2".into();
            snap.tabs.push(tab2);
            let mut pane2 = snap.panes[0].clone();
            pane2.pane_id = "w2:p1".into();
            pane2.workspace_id = "w2".into();
            pane2.tab_id = "w2:t1".into();
            snap.panes.push(pane2);
            let mut agent2 = snap.agents[0].clone();
            agent2.pane_id = "w2:p1".into();
            agent2.workspace_id = "w2".into();
            agent2.tab_id = "w2:t1".into();
            agent2.agent_status = AgentStatus::Blocked;
            snap.agents.push(agent2);
            view.endpoints[0].live = view.live.clone();

            let perm_transcript = Transcript {
                agent: "claude".into(),
                permissions: vec![Permission {
                    call_id: None,
                    id: PermissionId(42),
                    options: vec![
                        PermissionOption {
                            id: "allow-once".into(),
                            kind: PermissionKind::AllowOnce,
                            name: "Allow once".into(),
                        },
                        PermissionOption {
                            id: "deny".into(),
                            kind: PermissionKind::RejectOnce,
                            name: "Deny".into(),
                        },
                    ],
                    question: None,
                    guest: None,
                    title: "Run cargo test?".into(),
                }],
                ..Transcript::default()
            };
            attach_chat(view, herdr_target("w1:p1"), perm_transcript);

            let q_transcript = Transcript {
                agent: "claude".into(),
                permissions: vec![Permission {
                    call_id: None,
                    id: PermissionId(43),
                    options: Vec::new(),
                    question: Some(Question {
                        file_token: None,
                        header: Some("Rebase".into()),
                        multiple: false,
                        options: vec![
                            QuestionOption {
                                description: None,
                                label: "Rebase locally without pushing".into(),
                            },
                            QuestionOption {
                                description: None,
                                label: "Rebase and force-push".into(),
                            },
                        ],
                        text: "How should we update the branch?".into(),
                    }),
                    guest: None,
                    title: "Question".into(),
                }],
                ..Transcript::default()
            };
            attach_chat(view, herdr_target("w2:p1"), q_transcript);

            view.open_palette(Filter::All, window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    // 1. Click primary inline button on row 0 (w1:p1 permission) -> Command::Answer delivered.
    let btn = cx.debug_bounds("palette-inline-action-0-0").unwrap();
    cx.simulate_click(btn.center(), Modifiers::none());
    view.update(cx, |view, _| {
        assert!(view.menu.palette.is_some());
        assert_eq!(
            queued_commands(view, "w1:p1"),
            vec![ChatCommand::Answer {
                option: "allow-once".into(),
                permission: PermissionId(42),
            }]
        );
    });

    // 2. Press `Y` (Shift-Y) -> approves remaining blocked row (w2:p1 question) via Command::AnswerQuestion.
    cx.simulate_keystrokes("shift-y");
    view.update(cx, |view, cx| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.search.read(cx).text(), "");
        assert_eq!(
            queued_commands(view, "w2:p1"),
            vec![ChatCommand::AnswerQuestion {
                permission: PermissionId(43),
                answers: vec!["Rebase locally without pushing".into()],
            }]
        );
    });
}

#[gpui::test]
fn inline_prompt_is_isolated_to_its_owning_host_and_remote_core_key(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        // Local host has w1:p1 blocked WITH an attached chat permission.
        let local_transcript = Transcript {
            agent: "claude".into(),
            permissions: vec![Permission {
                call_id: None,
                id: PermissionId(7),
                options: vec![PermissionOption {
                    id: "allow-once".into(),
                    kind: PermissionKind::AllowOnce,
                    name: "Allow once".into(),
                }],
                question: None,
                guest: None,
                title: "Local secret prompt".into(),
            }],
            ..Transcript::default()
        };
        attach_chat(&mut view, herdr_target("w1:p1"), local_transcript);

        // Remote host ALSO has pane ID `w1:p1` blocked.
        let mut remote = crate::endpoint::Endpoint::new(
            "ssh:box".into(),
            "Box".into(),
            sheprd_client::ConnectTarget::Ssh {
                target: "box".into(),
                session: "default".into(),
            },
            true,
        );
        remote.live.snapshot = Some(Arc::new(snapshot()));
        remote.live.status = crate::state::ConnectionStatus::Connected;
        view.endpoints.push(remote);
        view
    });

    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
        window.draw(cx).clear(cx);
    });

    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        let pane_rows: Vec<_> = palette
            .entries
            .iter()
            .filter_map(|entry| match &entry.action {
                Action::Go {
                    endpoint,
                    target: NavigationTarget::Pane(pane_id),
                    ..
                } if pane_id == "w1:p1" => Some((endpoint.as_str(), entry)),
                _ => None,
            })
            .collect();
        assert_eq!(pane_rows.len(), 2);
        let local_row = pane_rows
            .iter()
            .find(|(ep, _)| *ep == crate::endpoint::LOCAL)
            .unwrap()
            .1;
        let remote_row = pane_rows.iter().find(|(ep, _)| *ep == "ssh:box").unwrap().1;
        assert!(local_row.deck.inline_prompt.is_some());
        assert!(
            remote_row.deck.inline_prompt.is_none(),
            "remote host sharing pane_id w1:p1 must never inherit selected host's chat prompt"
        );
        assert!(remote_row.deck.snippet.is_none());
    });

    // Switching selected host while the palette is open refuses stale inline approval.
    view.update(cx, |view, cx| {
        let prompt = view
            .menu
            .palette
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .find_map(|entry| entry.deck.inline_prompt.clone())
            .unwrap();
        view.selected_endpoint = 1;
        let sent = view.answer_palette_inline(
            prompt.chat_pane_id,
            prompt.target,
            prompt.endpoint,
            prompt.permission_id,
            prompt.options[0].command.clone(),
            cx,
        );
        assert!(!sent);
        assert!(view.menu.palette.as_ref().unwrap().answered.is_empty());
        assert!(view.menu.palette.as_ref().unwrap().error.is_some());
        assert!(queued_commands(view, "w1:p1").is_empty());
    });
}

#[gpui::test]
fn remote_core_tab_uses_host_scoped_chat_key_not_local_core_key(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let terminal = TerminalId::new("t1").unwrap();
    cx.update(|window, cx| {
        Store::default().install(cx);
        view.update(cx, |view, cx| {
            // Attach a LOCAL `core:t1` chat with a pending permission.
            let local_core_transcript = Transcript {
                agent: "claude".into(),
                permissions: vec![Permission {
                    call_id: None,
                    id: PermissionId(99),
                    options: vec![PermissionOption {
                        id: "allow-once".into(),
                        kind: PermissionKind::AllowOnce,
                        name: "Allow once".into(),
                    }],
                    question: None,
                    guest: None,
                    title: "Local core prompt".into(),
                }],
                ..Transcript::default()
            };
            attach_chat(
                view,
                Target {
                    endpoint: EndpointId::random(),
                    existing: None,
                    pane_id: crate::chat::core_pane::key(&terminal),
                    route: Route::Local,
                    surface: Surface::Core(terminal.clone()),
                },
                local_core_transcript,
            );

            // Open a REMOTE core tab with the same terminal ID `t1` on `ssh:box`.
            let remote_host = CoreHost::Remote(Scope::endpoint("ssh:box"));
            let (scope, workspace) = view.browser_key().unwrap();
            let panes = Panes::single(terminal.clone());
            let tab = Store::update(cx, |store| {
                store.open(
                    scope,
                    &workspace,
                    Some(Location::core_terminal(panes.clone(), false)),
                    None,
                )
            })
            .unwrap();
            view.core_terminals.show_on_for_test(
                tab,
                remote_host,
                panes,
                false,
                vec![TerminalInfo {
                    agent: AgentStatus::Blocked,
                    cwd: None,
                    foreground: None,
                    id: terminal.clone(),
                    labels: Default::default(),
                    name: Some("remote-worker".into()),
                    reporter: None,
                    state: RunState::Running,
                    title: None,
                }],
            );

            view.open_palette(Filter::All, window, cx);
            let palette = view.menu.palette.as_ref().unwrap();
            let core_entry = palette
                .entries
                .iter()
                .find(|entry| {
                    matches!(
                        entry.action,
                        Action::Core {
                            terminal: Some(_),
                            ..
                        }
                    )
                })
                .unwrap();
            assert!(
                core_entry.deck.inline_prompt.is_none(),
                "remote core tab must not inherit local core:t1 chat prompt"
            );
        });
    });
}

#[gpui::test]
fn failed_inline_send_keeps_buttons_visible_and_reports_error(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let transcript = Transcript {
                agent: "claude".into(),
                permissions: vec![Permission {
                    call_id: None,
                    id: PermissionId(55),
                    options: vec![PermissionOption {
                        id: "allow-once".into(),
                        kind: PermissionKind::AllowOnce,
                        name: "Allow once".into(),
                    }],
                    question: None,
                    guest: None,
                    title: "Run tests?".into(),
                }],
                ..Transcript::default()
            };
            attach_chat(view, herdr_target("w1:p1"), transcript);

            // Fill pending commands to MAX_PENDING (32) so the next submit returns Error::Busy.
            let pane = view.chats.pane_mut("w1:p1").unwrap();
            for _ in 0..32 {
                pane.session.submit(ChatCommand::Cancel).unwrap();
            }

            view.open_palette(Filter::All, window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    let btn = cx.debug_bounds("palette-inline-action-0-0").unwrap();
    cx.simulate_click(btn.center(), Modifiers::none());
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert!(
            palette.answered.is_empty(),
            "failed send must not mark answered"
        );
        assert!(palette.error.is_some(), "failed send must surface an error");
    });
    assert!(
        cx.debug_bounds("palette-inline-action-0-0").is_some(),
        "buttons must remain available for retry after failed send"
    );
}

#[gpui::test]
fn long_project_chips_and_long_inline_answer_buttons_stay_within_narrow_360px_window(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.simulate_resize(size(px(360.), px(460.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let snap = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            snap.workspaces[0].worktree = Some(ClientShellWorktree {
                key: "/code/extremely-long-repository-name".into(),
                label: "super-long-repository-name-that-would-overflow-without-truncation-"
                    .repeat(3),
                is_linked_worktree: true,
            });
            snap.agents[0].agent_status = AgentStatus::Blocked;
            view.endpoints[0].live = view.live.clone();

            let transcript = Transcript {
                agent: "claude".into(),
                permissions: vec![Permission {
                    call_id: None,
                    id: PermissionId(77),
                    options: Vec::new(),
                    question: Some(Question {
                        file_token: None,
                        header: Some("Choice".into()),
                        multiple: false,
                        options: vec![
                            QuestionOption {
                                description: None,
                                label: "Allow this very long command option once".into(),
                            },
                            QuestionOption {
                                description: None,
                                label: "Always allow this very long command option".into(),
                            },
                        ],
                        text: "Pick a strategy?".into(),
                    }),
                    guest: None,
                    title: "Question".into(),
                }],
                ..Transcript::default()
            };
            attach_chat(view, herdr_target("w1:p1"), transcript);
            view.open_palette(Filter::All, window, cx);
        });
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });

    for selector in [
        "palette-deck-chip-project-0",
        "palette-inline-action-0-0",
        "palette-inline-action-0-1",
    ] {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} missing"));
        assert!(
            bounds.left() >= px(0.) && bounds.right() <= px(360.),
            "{selector} overflowed 360px: {bounds:?}"
        );
    }

    // Also verify long project chip truncation in Navigation mode.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_palette_filter(Filter::Navigation, cx)
        });
        window.draw(cx).clear(cx);
    });
    let nav_chip = cx.debug_bounds("palette-deck-chip-project-0").unwrap();
    assert!(
        nav_chip.left() >= px(0.) && nav_chip.right() <= px(360.),
        "nav project chip overflowed 360px: {nav_chip:?}"
    );
}

#[gpui::test]
fn live_row_timer_ticks_on_refresh_palette(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let transcript = Transcript {
                agent: "claude".into(),
                turn: Some(Turn {
                    started_ms: crate::chat::now_ms().saturating_sub(5_000),
                }),
                ..Transcript::default()
            };
            attach_chat(view, herdr_target("w1:p1"), transcript);
            view.open_palette(Filter::All, window, cx);
            let palette = view.menu.palette.as_mut().unwrap();
            let prev = palette.last_time_tick_secs;
            assert!(!palette.tick_time(prev));
            assert!(palette.tick_time(prev + 1));
            assert_eq!(palette.last_time_tick_secs, prev + 1);
        });
    });
}
