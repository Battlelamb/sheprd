//! Concept 05 Command Deck regression tests: quick-filter chip strip,
//! attention-first ordering, `1`–`9` teleport badges/keys, inline blocked-agent
//! actions & `Y` approval, `⇧↵` split opening, and high-signal row layout.

use super::*;
use crate::{
    browser::{Location, Store},
    core_terminals::panes::Panes,
};
use sheprd_backend::{RunState, TerminalId, TerminalInfo};
use sheprd_chat_protocol::{
    Command as ChatCommand, Entry as ChatEntry, EntryId, EntryKind, Permission, PermissionId,
    PermissionKind, PermissionOption, Question, QuestionOption, Transcript, Turn,
};
use sheprd_client::protocol::{AgentStatus, ClientShellWorktree};
use std::collections::HashSet;

/// Builds a multi-project fixture where the raw snapshot lists an idle agent
/// first, a working agent second, a done agent third, and a blocked agent last
/// so attention-first ordering is visibly exercised.
fn deck_fixture(window: &mut Window, cx: &mut Context<SheprdWindow>) -> SheprdWindow {
    let mut view = fixture_window(window, cx);
    let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());

    // Workspace 1 (`moonframe`): idle agent first in raw order.
    snapshot.workspaces[0].workspace_id = "w1".into();
    snapshot.workspaces[0].label = "metal-fence".into();
    snapshot.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "/code/moonframe".into(),
        label: "moonframe".into(),
        is_linked_worktree: true,
    });
    snapshot.agents[0].pane_id = "w1:p1".into();
    snapshot.agents[0].display_agent = Some("Codex".into());
    snapshot.agents[0].agent = Some("codex".into());
    snapshot.agents[0].agent_status = AgentStatus::Idle;
    snapshot.agents[0].state_labels.clear();

    // Add workspaces w2 (herdr-gpui, working), w3 (herdr-gpui, done), w4 (rex, blocked).
    let extra = [
        (
            2,
            "w2",
            "feat-sidebar",
            "herdr-gpui",
            "Claude",
            "claude",
            AgentStatus::Working,
        ),
        (
            3,
            "w3",
            "web-shares",
            "herdr-gpui",
            "Gemini",
            "gemini",
            AgentStatus::Done,
        ),
        (
            4,
            "w4",
            "fix-ci-tests",
            "rex",
            "Claude",
            "claude",
            AgentStatus::Blocked,
        ),
    ];
    for (num, ws_id, ws_label, repo, display, kind, status) in extra {
        let mut ws = snapshot.workspaces[0].clone();
        ws.workspace_id = ws_id.into();
        ws.active_tab_id = format!("{ws_id}:t1");
        ws.number = num;
        ws.label = ws_label.into();
        ws.branch = Some(ws_label.into());
        ws.worktree = Some(ClientShellWorktree {
            key: format!("/code/{repo}"),
            label: repo.into(),
            is_linked_worktree: true,
        });
        ws.focused = false;
        snapshot.workspaces.push(ws);

        let mut tab = snapshot.tabs[0].clone();
        tab.tab_id = format!("{ws_id}:t1");
        tab.workspace_id = ws_id.into();
        tab.label = ws_label.into();
        tab.focused = false;
        snapshot.tabs.push(tab);

        let mut pane = snapshot.panes[0].clone();
        pane.pane_id = format!("{ws_id}:p1");
        pane.workspace_id = ws_id.into();
        pane.tab_id = format!("{ws_id}:t1");
        pane.label = Some(ws_label.into());
        pane.focused = false;
        snapshot.panes.push(pane);

        let mut agent = snapshot.agents[0].clone();
        agent.pane_id = format!("{ws_id}:p1");
        agent.workspace_id = ws_id.into();
        agent.tab_id = format!("{ws_id}:t1");
        agent.display_agent = Some(display.into());
        agent.agent = Some(kind.into());
        agent.title = Some(ws_label.into());
        agent.agent_status = status;
        agent.focused = false;
        snapshot.agents.push(agent);
    }
    view.endpoints[0].live = view.live.clone();
    view
}

fn filtered_statuses(palette: &Palette) -> Vec<Option<AgentStatus>> {
    palette
        .filtered
        .iter()
        .map(|hit| palette.entries[hit.index].status)
        .collect()
}

#[gpui::test]
fn attention_first_ordering_promotes_blocked_then_working_then_done_in_all(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(deck_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
        window.draw(cx).clear(cx);
    });
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        let top_four: Vec<_> = filtered_statuses(palette).into_iter().take(4).collect();
        assert_eq!(
            top_four,
            [
                Some(AgentStatus::Blocked),
                Some(AgentStatus::Working),
                Some(AgentStatus::Done),
                Some(AgentStatus::Idle),
            ]
        );
        // Elevated agent rows sit flush (depth 0) rather than dangling indented.
        assert!(palette.filtered[..4].iter().all(|hit| hit.depth == 0));
    });

    // Switching to Go To preserves its workspace tree order.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.set_palette_filter(Filter::Navigation, cx)
        });
        window.draw(cx).clear(cx);
    });
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(
            palette.entries[palette.filtered[0].index].label,
            "metal-fence"
        );
    });
}

#[gpui::test]
fn quick_filter_chips_narrow_by_status_and_active_project(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(deck_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
        window.draw(cx).clear(cx);
    });
    for selector in [
        "palette-deck-chips",
        "palette-deck-chip-all",
        "palette-deck-chip-blocked",
        "palette-deck-chip-working",
        "palette-deck-chip-project-0",
        "palette-deck-chip-project-1",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }

    // Click Needs You -> only blocked agent rows remain.
    let blocked_chip = cx.debug_bounds("palette-deck-chip-blocked").unwrap();
    cx.simulate_click(blocked_chip.center(), Modifiers::none());
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.quick_filter, deck::QuickFilter::NeedsYou);
        assert_eq!(filtered_statuses(palette), [Some(AgentStatus::Blocked)]);
    });

    // Click Working -> only working agent rows remain.
    let working_chip = cx.debug_bounds("palette-deck-chip-working").unwrap();
    cx.simulate_click(working_chip.center(), Modifiers::none());
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.quick_filter, deck::QuickFilter::Working);
        assert_eq!(filtered_statuses(palette), [Some(AgentStatus::Working)]);
    });

    // Click first project chip (rex, prioritized because it has the blocked agent).
    let project_chip = cx.debug_bounds("palette-deck-chip-project-0").unwrap();
    cx.simulate_click(project_chip.center(), Modifiers::none());
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(
            palette.quick_filter,
            deck::QuickFilter::Project("rex".into())
        );
        assert!(!palette.filtered.is_empty());
        assert!(
            palette
                .filtered
                .iter()
                .all(|hit| palette.entries[hit.index].deck.project.as_deref() == Some("rex"))
        );
    });

    // Clicking the active project chip again toggles back to All.
    let project_chip = cx.debug_bounds("palette-deck-chip-project-0").unwrap();
    cx.simulate_click(project_chip.center(), Modifiers::none());
    view.read_with(cx, |view, _| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.quick_filter, deck::QuickFilter::All);
    });
}

/// Adds a connected remote host whose rows can be activated in headless tests
/// without a live local daemon socket.
fn remote_deck_fixture(window: &mut Window, cx: &mut Context<SheprdWindow>) -> SheprdWindow {
    let mut view = fixture_window(window, cx);
    // Keep the local snapshot minimal (no agents) so the remote host's blocked
    // and working agents rank at rows 0 and 1.
    let local = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
    local.agents.clear();
    view.endpoints[0].live = view.live.clone();

    let mut remote_snapshot = snapshot();
    remote_snapshot.workspaces[0].workspace_id = "rw1".into();
    remote_snapshot.workspaces[0].label = "fix-ci-tests".into();
    remote_snapshot.workspaces[0].worktree = Some(ClientShellWorktree {
        key: "/code/rex".into(),
        label: "rex".into(),
        is_linked_worktree: true,
    });
    remote_snapshot.tabs[0].tab_id = "rw1:t1".into();
    remote_snapshot.tabs[0].workspace_id = "rw1".into();
    remote_snapshot.panes[0].pane_id = "rw1:p1".into();
    remote_snapshot.panes[0].workspace_id = "rw1".into();
    remote_snapshot.panes[0].tab_id = "rw1:t1".into();
    remote_snapshot.agents[0].pane_id = "rw1:p1".into();
    remote_snapshot.agents[0].workspace_id = "rw1".into();
    remote_snapshot.agents[0].tab_id = "rw1:t1".into();
    remote_snapshot.agents[0].agent_status = AgentStatus::Blocked;

    let mut ws2 = remote_snapshot.workspaces[0].clone();
    ws2.workspace_id = "rw2".into();
    ws2.active_tab_id = "rw2:t1".into();
    ws2.number = 2;
    ws2.label = "feat-sidebar".into();
    ws2.worktree = Some(ClientShellWorktree {
        key: "/code/herdr-gpui".into(),
        label: "herdr-gpui".into(),
        is_linked_worktree: true,
    });
    remote_snapshot.workspaces.push(ws2);
    let mut tab2 = remote_snapshot.tabs[0].clone();
    tab2.tab_id = "rw2:t1".into();
    tab2.workspace_id = "rw2".into();
    remote_snapshot.tabs.push(tab2);
    let mut pane2 = remote_snapshot.panes[0].clone();
    pane2.pane_id = "rw2:p1".into();
    pane2.workspace_id = "rw2".into();
    pane2.tab_id = "rw2:t1".into();
    remote_snapshot.panes.push(pane2);
    let mut agent2 = remote_snapshot.agents[0].clone();
    agent2.pane_id = "rw2:p1".into();
    agent2.workspace_id = "rw2".into();
    agent2.tab_id = "rw2:t1".into();
    agent2.display_agent = Some("Codex".into());
    agent2.agent = Some("codex".into());
    agent2.agent_status = AgentStatus::Working;
    remote_snapshot.agents.push(agent2);

    let mut remote = crate::endpoint::Endpoint::new(
        "ssh:box".into(),
        "linux-ci".into(),
        sheprd_client::ConnectTarget::Ssh {
            target: "unused".into(),
            session: "default".into(),
        },
        true,
    );
    remote.live.snapshot = Some(Arc::new(remote_snapshot));
    remote.live.status = crate::state::ConnectionStatus::Connected;
    view.endpoints.push(remote);
    view
}

#[gpui::test]
fn numbered_keycaps_teleport_when_empty_or_with_modifier_and_type_digits_when_searching(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(remote_deck_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    assert!(cx.debug_bounds("palette-keycap-0").is_some());
    assert!(cx.debug_bounds("palette-keycap-1").is_some());

    // Pressing plain `2` with an empty query teleports directly to row 1 (working agent rw2:p1).
    cx.simulate_keystrokes("2");
    view.read_with(cx, |view, _| {
        assert!(view.menu.palette.is_none());
        assert_eq!(
            view.pending_navigation,
            Some(NavigationTarget::Pane("rw2:p1".into()))
        );
    });

    // Reopen on the local host, type a query, then `1` types into the search field instead of teleporting.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.selected_endpoint = 0;
            view.pending_navigation = None;
            view.open_palette(Filter::All, window, cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.simulate_input("fix");
    cx.simulate_input("1");
    view.read_with(cx, |view, cx| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.search.read(cx).text(), "fix1");
    });

    // Clear and search for "codex", then Alt+1 teleports even while the query is non-empty.
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let search = view.menu.palette.as_ref().unwrap().search.clone();
            search.update(cx, |input, cx| input.clear(cx));
        });
    });
    cx.simulate_input("codex");
    cx.simulate_keystrokes("alt-1");
    view.read_with(cx, |view, _| {
        assert!(view.menu.palette.is_none());
        assert_eq!(
            view.pending_navigation,
            Some(NavigationTarget::Pane("rw2:p1".into()))
        );
    });
}

#[gpui::test]
fn blocked_agent_without_structured_choices_shows_needs_you_and_does_not_swallow_y(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(remote_deck_fixture);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
    });
    // Row 0 is the blocked agent rw1:p1 without an attached chat: shows "Needs you", no buttons.
    assert!(cx.debug_bounds("palette-needs-you-0").is_some());
    assert!(cx.debug_bounds("palette-inline-action-0-0").is_none());

    // Plain `y` types normally into the search field when no structured inline prompt exists.
    cx.simulate_input("y");
    view.read_with(cx, |view, cx| {
        let palette = view.menu.palette.as_ref().unwrap();
        assert_eq!(palette.search.read(cx).text(), "y");
    });

    // Clearing and pressing Enter jumps directly to the blocked agent.
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let search = view.menu.palette.as_ref().unwrap().search.clone();
            search.update(cx, |input, cx| input.clear(cx));
        });
    });
    cx.simulate_keystrokes("enter");
    view.read_with(cx, |view, _| {
        assert!(view.menu.palette.is_none());
        assert_eq!(
            view.pending_navigation,
            Some(NavigationTarget::Pane("rw1:p1".into()))
        );
    });
}

#[test]
fn chat_meta_extracts_permissions_structured_questions_snippets_and_live_times() {
    let mut answered = HashSet::new();
    let target = crate::chat::Target {
        endpoint: sheprd_chat_protocol::EndpointId::random(),
        existing: None,
        pane_id: "p1".into(),
        route: crate::chat::Route::Local,
        surface: crate::chat::Surface::Herdr,
    };

    // 1. Standard permission request prefers AllowOnce as primary and AllowAlways as secondary.
    let perm = Permission {
        call_id: None,
        id: PermissionId(1),
        options: vec![
            PermissionOption {
                id: "reject".into(),
                kind: PermissionKind::RejectOnce,
                name: "Deny".into(),
            },
            PermissionOption {
                id: "always".into(),
                kind: PermissionKind::AllowAlways,
                name: "Allow always".into(),
            },
            PermissionOption {
                id: "once".into(),
                kind: PermissionKind::AllowOnce,
                name: "Allow once".into(),
            },
        ],
        question: None,
        guest: None,
        title: "Run cargo test".into(),
    };
    let (prompt, was_answered) = deck::inline_prompt_from_permission(
        "p1",
        target.clone(),
        Some(crate::endpoint::LOCAL.into()),
        &perm,
        false,
        &answered,
    );
    assert!(!was_answered);
    let prompt = prompt.unwrap();
    assert_eq!(prompt.options.len(), 2);
    assert_eq!(prompt.options[0].label, "Allow once");
    assert!(prompt.options[0].primary);
    assert_eq!(prompt.options[1].label, "Allow always");
    assert!(!prompt.options[1].primary);

    // Read-only transcripts never expose inline action buttons.
    assert!(
        deck::inline_prompt_from_permission(
            "p1",
            target.clone(),
            Some(crate::endpoint::LOCAL.into()),
            &perm,
            true,
            &answered,
        )
        .0
        .is_none()
    );

    // Already-answered permissions mark `answered` and suppress duplicate buttons.
    answered.insert(("p1".into(), PermissionId(1)));
    let (prompt, was_answered) = deck::inline_prompt_from_permission(
        "p1",
        target.clone(),
        Some(crate::endpoint::LOCAL.into()),
        &perm,
        false,
        &answered,
    );
    assert!(prompt.is_none());
    assert!(was_answered);

    // 2. Single-choice structured Question produces AnswerQuestion buttons.
    let q_perm = Permission {
        call_id: None,
        id: PermissionId(2),
        options: Vec::new(),
        question: Some(Question {
            file_token: None,
            header: Some("Strategy".into()),
            multiple: false,
            options: vec![
                QuestionOption {
                    description: None,
                    label: "Rebase locally".into(),
                },
                QuestionOption {
                    description: None,
                    label: "Rebase + push".into(),
                },
            ],
            text: "How should we update the branch?".into(),
        }),
        guest: None,
        title: "Question".into(),
    };
    let (prompt, _) = deck::inline_prompt_from_permission(
        "p1",
        target.clone(),
        Some(crate::endpoint::LOCAL.into()),
        &q_perm,
        false,
        &HashSet::new(),
    );
    let prompt = prompt.unwrap();
    assert_eq!(prompt.options[0].label, "Rebase locally");
    assert_eq!(
        prompt.options[0].command,
        ChatCommand::AnswerQuestion {
            permission: PermissionId(2),
            answers: vec!["Rebase locally".into()],
        }
    );

    // Multi-select questions fall back safely to no inline buttons.
    let mut multi = q_perm.clone();
    multi.question.as_mut().unwrap().multiple = true;
    assert!(
        deck::inline_prompt_from_permission(
            "p1",
            target.clone(),
            Some(crate::endpoint::LOCAL.into()),
            &multi,
            false,
            &HashSet::new(),
        )
        .0
        .is_none()
    );

    // 3. Transcript snippet & live timestamp extraction (updates as clock advances).
    let mut transcript = Transcript::default();
    transcript.entries.push(ChatEntry {
        id: EntryId(1),
        kind: EntryKind::Agent {
            text: "Running clippy across 3 crates\nsecond line".into(),
        },
    });
    transcript.turn = Some(Turn {
        started_ms: 100_000,
    });
    let mut meta = deck::RowMeta::default();
    deck::apply_chat_meta(
        &mut meta,
        &target,
        Some(crate::endpoint::LOCAL.into()),
        &transcript,
        None,
        &HashSet::new(),
    );
    assert_eq!(
        meta.snippet.as_deref(),
        Some("Running clippy across 3 crates")
    );
    let row_time = meta.time.unwrap();
    assert_eq!(
        row_time,
        deck::RowTime::Running {
            started_ms: 100_000
        }
    );
    assert_ne!(row_time.format(105_000), row_time.format(112_000));
}

#[gpui::test]
fn shift_enter_opens_herdr_2_pane_in_a_split_group(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let terminal = TerminalId::new("t1").unwrap();
    cx.update(|window, cx| {
        Store::default().install(cx);
        view.update(cx, |view, cx| {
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
            view.core_terminals.show_for_test(
                tab,
                panes,
                false,
                vec![TerminalInfo {
                    agent: AgentStatus::Working,
                    cwd: None,
                    foreground: None,
                    id: terminal.clone(),
                    labels: Default::default(),
                    name: Some("worker".into()),
                    reporter: None,
                    state: RunState::Running,
                    title: None,
                }],
            );
            view.open_palette(Filter::All, window, cx);
            // Select the Herdr 2 worker row.
            let palette = view.menu.palette.as_mut().unwrap();
            palette.selected = palette
                .filtered
                .iter()
                .position(|hit| matches!(palette.entries[hit.index].action, Action::Core { .. }))
                .unwrap();
        });
        window.draw(cx).clear(cx);
    });
    cx.simulate_keystrokes("shift-enter");
    view.read_with(cx, |view, _| {
        assert!(view.menu.palette.is_none());
        assert_eq!(view.group_slots().len(), 2);
    });
}

#[gpui::test]
fn command_deck_narrow_and_wide_layouts_keep_chips_keycaps_and_footer_in_bounds(
    cx: &mut TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = deck_fixture(window, cx);
        let mut remote = crate::endpoint::Endpoint::new(
            "ssh:box".into(),
            "linux-ci".into(),
            sheprd_client::ConnectTarget::Ssh {
                target: "unused".into(),
                session: "default".into(),
            },
            true,
        );
        remote.live.snapshot = Some(Arc::new(snapshot()));
        remote.live.status = crate::state::ConnectionStatus::Connected;
        view.endpoints.push(remote);
        view
    });
    for (width, height) in [(360., 420.), (900., 700.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| view.open_palette(Filter::All, window, cx));
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
        });
        for selector in [
            "palette-deck-chips",
            "palette-deck-chip-all",
            "palette-deck-chip-blocked",
            "palette-row-0",
            "palette-keycap-0",
            "palette-needs-you-0",
            "palette-status",
        ] {
            let bounds = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} missing at {width}x{height}"));
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{selector} at {width}x{height}: {bounds:?}"
            );
            assert!(
                bounds.top() >= px(0.) && bounds.bottom() <= px(height),
                "{selector} at {width}x{height}: {bounds:?}"
            );
        }
    }
}
