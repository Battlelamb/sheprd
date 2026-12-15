use super::*;

#[gpui::test]
fn merged_hosts_groups_multiple_hosts_under_one_project_and_toggles_cleanly(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.sidebar_style.merge_hosts = crate::config::MergeHosts::Merged;
        // Local checkout of `sheprd`.
        let local_snap = Arc::make_mut(
            view.live
                .snapshot
                .as_mut()
                .unwrap_or_else(|| panic!("missing local snapshot")),
        );
        local_snap.workspaces[0].label = "main".into();
        local_snap.workspaces[0].branch = Some("main".into());
        local_snap.workspaces[0].worktree = serde_json::from_value(serde_json::json!({
            "key": "/Users/me/sheprd/.git",
            "label": "sheprd",
            "is_linked_worktree": false,
        }))
        .unwrap_or_else(|e| panic!("worktree json failed: {e}"));
        local_snap.workspaces.truncate(1);

        // Remote checkout of the same `sheprd` repo on another machine.
        let mut remote = crate::endpoint::Endpoint::new(
            "ssh:studio".into(),
            "studio".into(),
            ConnectTarget::Ssh {
                target: "studio.invalid".into(),
                session: "default".into(),
            },
            true,
        );
        let mut remote_snap = local_snap.clone();
        remote_snap.workspaces[0].workspace_id = "w-remote".into();
        remote_snap.workspaces[0].label = "feat-remote".into();
        remote_snap.workspaces[0].branch = Some("feat/remote".into());
        remote_snap.workspaces[0].worktree = serde_json::from_value(serde_json::json!({
            "key": "/home/me/sheprd/.git",
            "label": "sheprd",
            "is_linked_worktree": true,
        }))
        .unwrap_or_else(|e| panic!("remote worktree json failed: {e}"));
        remote.live.snapshot = Some(Arc::new(remote_snap));
        view.endpoints.push(remote);
        view
    });

    cx.simulate_resize(size(px(800.), px(600.)));
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // With `features.moonframe_layouts` off (the default), hosts stay separate
    // and the quick Merged toggle is hidden even if `sidebar_style.merge_hosts` is true.
    assert!(
        cx.debug_bounds("host-ssh:studio").is_some(),
        "per-host header must remain visible while moonframe_layouts is disabled"
    );
    assert!(
        cx.debug_bounds("merged-project-name:sheprd").is_none(),
        "projects must not merge while moonframe_layouts is disabled"
    );
    assert!(
        cx.debug_bounds("sidebar-merge-hosts").is_none(),
        "Merged toggle button must stay hidden while moonframe_layouts is disabled"
    );

    // Enabling `features.moonframe_layouts` activates merged hosts immediately.
    view.update(cx, |view, cx| {
        view.config.features.moonframe_layouts = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // One unified project header replaces separate per-host headers, grouping
    // worktrees under compact host sub-headers instead of per-row chip lines.
    assert!(
        cx.debug_bounds("merged-project-name:sheprd").is_some(),
        "expected unified project header for `sheprd`"
    );
    assert!(
        cx.debug_bounds("merged-subgroup-name:sheprd-local")
            .is_some(),
        "expected Local host sub-header under `sheprd`"
    );
    assert!(
        cx.debug_bounds("merged-subgroup-name:sheprd-ssh:studio")
            .is_some(),
        "expected studio host sub-header under `sheprd`"
    );
    assert!(
        cx.debug_bounds("merged-ws-local-w0").is_some(),
        "expected Local worktree row under its host sub-header"
    );
    assert!(
        cx.debug_bounds("merged-ws-ssh:studio-w-remote").is_some(),
        "expected studio worktree row under its host sub-header"
    );
    assert!(
        cx.debug_bounds("merged-chip-local-w0").is_none(),
        "must not emit extra per-row host chip lines"
    );
    assert!(
        cx.debug_bounds("merged-chip-ssh:studio-w-remote").is_none(),
        "must not emit extra per-row host chip lines"
    );
    assert!(
        cx.debug_bounds("host-ssh:studio").is_none(),
        "per-host header should be hidden while merge_hosts is enabled"
    );
    let toggle_bounds = cx
        .debug_bounds("sidebar-merge-hosts")
        .unwrap_or_else(|| panic!("expected quick Merged toggle button in the Spaces heading"));

    // Clicking the toggle in Merged mode advances to Hide host: worktrees sit
    // directly under the project header with no host sub-headers.
    cx.simulate_click(toggle_bounds.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.config.sidebar_style.merge_hosts,
            crate::config::MergeHosts::HideHost
        );
    });
    assert!(
        cx.debug_bounds("merged-project-name:sheprd").is_some(),
        "expected unified project header while in Hide host mode"
    );
    assert!(
        cx.debug_bounds("merged-subgroup-name:sheprd-local")
            .is_none(),
        "Hide host must omit host sub-headers"
    );
    assert!(
        cx.debug_bounds("merged-subgroup-name:sheprd-ssh:studio")
            .is_none(),
        "Hide host must omit host sub-headers"
    );
    assert!(
        cx.debug_bounds("merged-ws-local-w0").is_some(),
        "expected Local worktree directly under project header in Hide host mode"
    );
    assert!(
        cx.debug_bounds("merged-ws-ssh:studio-w-remote").is_some(),
        "expected studio worktree directly under project header in Hide host mode"
    );

    // Clicking again advances from Hide host to By host, restoring per-host headers.
    let toggle_bounds = cx
        .debug_bounds("sidebar-merge-hosts")
        .unwrap_or_else(|| panic!("expected quick toggle button in Hide host mode"));
    cx.simulate_click(toggle_bounds.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, _| {
        assert_eq!(
            view.config.sidebar_style.merge_hosts,
            crate::config::MergeHosts::ByHost
        );
    });
    assert!(
        cx.debug_bounds("host-ssh:studio").is_some(),
        "expected per-host header after cycling to By host"
    );
}

#[gpui::test]
fn merged_hosts_compact_mode_keeps_worktrees_single_line_and_groups_by_host(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.config.features.moonframe_layouts = true;
        view.config.sidebar_style.merge_hosts = crate::config::MergeHosts::Merged;
        view.config.layout.mode = crate::config::LayoutMode::new(
            crate::config::Density::Compact,
            crate::config::Style::Flat,
        );

        // Local Herdr 1: two worktrees of `ms-hub`.
        let local_snap = Arc::make_mut(
            view.live
                .snapshot
                .as_mut()
                .unwrap_or_else(|| panic!("missing local snapshot")),
        );
        local_snap.workspaces.truncate(2);
        local_snap.workspaces[0].workspace_id = "w-local-1".into();
        local_snap.workspaces[0].label = "ms-hub".into();
        local_snap.workspaces[0].branch = Some("main".into());
        local_snap.workspaces[0].worktree = serde_json::from_value(serde_json::json!({
            "key": "/Users/me/ms-hub/.git",
            "label": "ms-hub",
            "is_linked_worktree": false,
        }))
        .unwrap_or_else(|e| panic!("worktree json failed: {e}"));
        local_snap.workspaces[1].workspace_id = "w-local-2".into();
        local_snap.workspaces[1].label = "write tools".into();
        local_snap.workspaces[1].branch = Some("write-tools".into());
        local_snap.workspaces[1].worktree = serde_json::from_value(serde_json::json!({
            "key": "/Users/me/ms-hub/.git",
            "label": "ms-hub",
            "is_linked_worktree": true,
        }))
        .unwrap_or_else(|e| panic!("worktree json failed: {e}"));
        let mut remote_snap = local_snap.clone();

        // Local Herdr 2 (kept session): one linked worktree of `ms-hub`.
        let h2_session = sheprd_session::Session {
            agents: Vec::new(),
            focused: None,
            workspaces: vec![sheprd_session::Workspace {
                ahead_behind: None,
                branch: Some("h2-worktree".into()),
                cwd: "/Users/me/ms-hub/h2-worktree".into(),
                custom_label: false,
                id: "w-local-h2".into(),
                keeper: sheprd_session::Keeper::App,
                label: "h2 worktree".into(),
                status: AgentStatus::Idle,
                tabs: Vec::new(),
                tokens: Vec::new(),
                worktree: Some(sheprd_session::Worktree {
                    key: "/Users/me/ms-hub/.git".into(),
                    label: "ms-hub".into(),
                    linked: true,
                }),
            }],
        };
        view.set_core_session_for_test(h2_session);

        // Remote host `herdr-2`: one `ms-hub` worktree + one standalone folder.
        let mut remote = crate::endpoint::Endpoint::new(
            "ssh:herdr-2".into(),
            "herdr-2".into(),
            ConnectTarget::Ssh {
                target: "herdr-2.invalid".into(),
                session: "default".into(),
            },
            true,
        );
        remote_snap.workspaces[0].workspace_id = "w-remote-hub".into();
        remote_snap.workspaces[0].label = "02 Calendar API".into();
        remote_snap.workspaces[0].branch = Some("calendar-api".into());
        remote_snap.workspaces[0].worktree = serde_json::from_value(serde_json::json!({
            "key": "/home/me/ms-hub/.git",
            "label": "ms-hub",
            "is_linked_worktree": true,
        }))
        .unwrap_or_else(|e| panic!("remote worktree json failed: {e}"));
        remote_snap.workspaces[1].workspace_id = "w-remote-solo".into();
        remote_snap.workspaces[1].label = "notes".into();
        remote_snap.workspaces[1].branch = None;
        remote_snap.workspaces[1].worktree = None;
        remote.live.snapshot = Some(Arc::new(remote_snap));
        view.endpoints.push(remote);
        view
    });

    cx.simulate_resize(size(px(800.), px(600.)));
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    let single_line_h = view.read_with(cx, |view, _| {
        let look = super::super::layout::for_config(&view.config, view.fill());
        px(look.row_height(super::super::line_height(&view.config.sidebar)))
    });

    let proj = cx
        .debug_bounds("merged-project-name:ms-hub")
        .unwrap_or_else(|| panic!("expected project header for ms-hub"));
    let sub_local_h1 = cx
        .debug_bounds("merged-subgroup-name:ms-hub-local:herdr")
        .unwrap_or_else(|| panic!("expected Local · H1 sub-header"));
    let sub_local_h2 = cx
        .debug_bounds("merged-subgroup-name:ms-hub-local:herdr-core")
        .unwrap_or_else(|| panic!("expected Local · H2 sub-header"));
    let sub_remote_h1 = cx
        .debug_bounds("merged-subgroup-name:ms-hub-ssh:herdr-2:herdr")
        .unwrap_or_else(|| panic!("expected herdr-2 · H1 sub-header"));

    let ws_local_1 = cx
        .debug_bounds("merged-ws-local-w-local-1")
        .unwrap_or_else(|| panic!("expected w-local-1 row"));
    let ws_local_2 = cx
        .debug_bounds("merged-ws-local-w-local-2")
        .unwrap_or_else(|| panic!("expected w-local-2 row"));
    let ws_local_h2 = cx
        .debug_bounds("merged-ws-local-w-local-h2")
        .unwrap_or_else(|| panic!("expected w-local-h2 row"));
    let ws_remote_hub = cx
        .debug_bounds("merged-ws-ssh:herdr-2-w-remote-hub")
        .unwrap_or_else(|| panic!("expected w-remote-hub row"));
    let ws_remote_solo = cx
        .debug_bounds("merged-ws-ssh:herdr-2-w-remote-solo")
        .unwrap_or_else(|| panic!("expected standalone remote row"));

    // Every worktree row in compact mode must stay strictly one line tall.
    for (name, bounds) in [
        ("w-local-1", ws_local_1),
        ("w-local-2", ws_local_2),
        ("w-local-h2", ws_local_h2),
        ("w-remote-hub", ws_remote_hub),
        ("w-remote-solo", ws_remote_solo),
    ] {
        assert_eq!(
            bounds.size.height, single_line_h,
            "{name} should stay one line tall in compact mode"
        );
    }

    // Order: project -> Local · H1 -> its worktrees -> Local · H2 -> its worktree -> herdr-2 · H1 -> its worktree.
    assert!(proj.bottom() <= sub_local_h1.top());
    assert!(sub_local_h1.bottom() <= ws_local_1.top());
    assert!(ws_local_1.bottom() <= ws_local_2.top());
    assert!(ws_local_2.bottom() <= sub_local_h2.top());
    assert!(sub_local_h2.bottom() <= ws_local_h2.top());
    assert!(ws_local_h2.bottom() <= sub_remote_h1.top());
    assert!(sub_remote_h1.bottom() <= ws_remote_hub.top());

    // Shortcut list matches the merged rendered order before any folds.
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.sidebar_workspaces(cx),
            vec![
                (0, "w-local-1".into()),
                (0, "w-local-2".into()),
                (0, "w-local-h2".into()),
                (1, "w-remote-hub".into()),
                (1, "w-remote-solo".into()),
            ]
        );
    });

    // Clicking a host sub-header collapses only its worktrees and hides them
    // from keyboard workspace shortcuts too.
    cx.simulate_click(sub_local_h1.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("merged-ws-local-w-local-1").is_none());
    assert!(cx.debug_bounds("merged-ws-local-w-local-2").is_none());
    assert!(cx.debug_bounds("merged-ws-local-w-local-h2").is_some());
    assert!(
        cx.debug_bounds("merged-ws-ssh:herdr-2-w-remote-hub")
            .is_some()
    );
    view.read_with(cx, |view, cx| {
        let listed = view.sidebar_workspaces(cx);
        assert_eq!(
            listed,
            vec![
                (0, "w-local-h2".into()),
                (1, "w-remote-hub".into()),
                (1, "w-remote-solo".into()),
            ]
        );
        let rows: Vec<(usize, &str)> = listed.iter().map(|(h, id)| (*h, id.as_str())).collect();
        assert_eq!(
            crate::sidebar::sidebar_step(
                &rows,
                Some(0),
                0,
                crate::controls::Command::NextWorkspace
            ),
            Some(1),
            "next workspace must skip folded subgroup rows"
        );
        assert_eq!(
            crate::sidebar::sidebar_step(
                &rows,
                Some(0),
                0,
                crate::controls::Command::PreviousWorkspace,
            ),
            Some(2),
            "previous workspace must wrap past folded subgroup rows"
        );
        assert_eq!(
            crate::sidebar::sidebar_step(
                &rows,
                None,
                0,
                crate::controls::Command::WorkspaceNumber(1),
            ),
            Some(0),
            "numbered shortcut 1 must land on the only visible Local row"
        );
        assert_eq!(
            crate::sidebar::sidebar_step(
                &rows,
                None,
                0,
                crate::controls::Command::WorkspaceNumber(2),
            ),
            None,
            "numbered shortcut 2 must not select hidden Local subgroup rows"
        );
    });

    // Hide host mode omits sub-headers, so previously folded subgroup members
    // become visible and selectable again without clearing the saved fold key.
    view.update(cx, |view, cx| {
        view.config.sidebar_style.merge_hosts = crate::config::MergeHosts::HideHost;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.sidebar_workspaces(cx),
            vec![
                (0, "w-local-1".into()),
                (0, "w-local-2".into()),
                (0, "w-local-h2".into()),
                (1, "w-remote-hub".into()),
                (1, "w-remote-solo".into()),
            ]
        );
    });
    view.update(cx, |view, cx| {
        view.config.sidebar_style.merge_hosts = crate::config::MergeHosts::Merged;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // Folding the project header hides every worktree in that project from shortcuts.
    let proj_header = cx
        .debug_bounds("merged-project-name:ms-hub")
        .unwrap_or_else(|| panic!("project header must remain visible"));
    cx.simulate_click(proj_header.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    view.read_with(cx, |view, cx| {
        assert_eq!(
            view.sidebar_workspaces(cx),
            vec![(1, "w-remote-solo".into())]
        );
    });
    let proj_header = cx
        .debug_bounds("merged-project-name:ms-hub")
        .unwrap_or_else(|| panic!("project header must remain visible while folded"));
    cx.simulate_click(proj_header.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // Clicking the sub-header again restores the folded sub-group.
    let sub_local_h1 = cx
        .debug_bounds("merged-subgroup-name:ms-hub-local:herdr")
        .unwrap_or_else(|| panic!("sub-header must remain visible while folded"));
    cx.simulate_click(sub_local_h1.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("merged-ws-local-w-local-1").is_some());
    assert!(cx.debug_bounds("merged-ws-local-w-local-2").is_some());
    view.read_with(cx, |view, cx| {
        assert_eq!(view.sidebar_workspaces(cx).len(), 5);
    });
}

#[gpui::test]
fn three_pane_native_sidebar_adds_clickable_project_header_and_extracts_main(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        let snap = Arc::make_mut(
            view.live
                .snapshot
                .as_mut()
                .unwrap_or_else(|| panic!("missing local snapshot")),
        );
        snap.workspaces.truncate(2);
        snap.workspaces[0].label = "sheprd".into();
        snap.workspaces[0].branch = Some("main".into());
        snap.workspaces[0].worktree = serde_json::from_value(serde_json::json!({
            "key": "/Users/me/sheprd/.git",
            "label": "sheprd",
            "is_linked_worktree": false,
        }))
        .unwrap_or_else(|e| panic!("worktree json failed: {e}"));
        snap.workspaces[1].label = "feat-ux".into();
        snap.workspaces[1].branch = Some("feat/ux".into());
        snap.workspaces[1].worktree = serde_json::from_value(serde_json::json!({
            "key": "/Users/me/sheprd/.git",
            "label": "sheprd",
            "is_linked_worktree": true,
        }))
        .unwrap_or_else(|e| panic!("worktree json failed: {e}"));
        view
    });

    cx.simulate_resize(size(px(800.), px(600.)));
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    // In Classic mode (three_pane = false), no separate project header is inserted.
    assert!(
        cx.debug_bounds("project-header-local-w0").is_none(),
        "Classic mode should not insert a separate 3-pane project header"
    );

    // With moonframe_layouts off (default), even three_pane = true stays in Classic mode.
    view.update(cx, |view, cx| {
        view.sidebar_link.three_pane = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(
        cx.debug_bounds("project-header-local-w0").is_none(),
        "three_pane must not insert a project header while moonframe_layouts is disabled"
    );

    // Enabling moonframe_layouts activates the clickable 3-Pane project header.
    view.update(cx, |view, cx| {
        view.config.features.moonframe_layouts = true;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    let header_bounds = cx
        .debug_bounds("project-header-local-w0")
        .unwrap_or_else(|| panic!("expected 3-pane clickable project header"));
    assert!(
        cx.debug_bounds("project-fold-local-w0").is_some(),
        "expected independent fold chevron on project header"
    );

    // Clicking the project header selects the project without collapsing its worktrees.
    cx.simulate_click(header_bounds.center(), Modifiers::default());
    cx.run_until_parked();
    view.read_with(cx, |view, _| {
        assert!(
            view.sidebar_link.is_project_picked(Some("local"), "sheprd"),
            "clicking project header should pick `sheprd`, got: {:?}",
            view.sidebar_link.pick
        );
        assert!(
            view.collapsed_repos.is_empty(),
            "clicking project header should not collapse the repo"
        );
    });
}
