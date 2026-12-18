use super::*;

/// The menu target's delete dialog, its checkout read from `dir`.
fn delete_with_scripts(
    view: &mut SheprdWindow,
    dir: &std::path::Path,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<SheprdWindow>,
) {
    view.open_workspace_menu("w1", Default::default(), window, cx);
    view.menu.page = Some(crate::menu::Page::Dialog(WorkspaceAction::DeleteWorktree));
    view.menu.deletion = Some(Deletion {
        path: Some(dir.to_str().unwrap().into()),
        root: Some("/repo".into()),
        ..Deletion::new(None, false)
    });
    view.read_archive_script(cx);
    assert!(!view.menu.deletion.as_ref().unwrap().ready());
}

#[gpui::test]
fn every_git_checkout_offers_its_scripts(cx: &mut gpui::TestAppContext) {
    use crate::worktree_scripts::ScriptKind;
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.status = crate::state::ConnectionStatus::Connected;
            let items = |view: &SheprdWindow| -> Vec<_> {
                view.workspace_items()
                    .into_iter()
                    .map(|(action, _)| action)
                    .collect()
            };
            // A main checkout runs, a linked one also sets up, a plain folder neither.
            for (id, run, setup) in [
                ("w3", true, false),
                ("w4", true, true),
                ("w0", false, false),
            ] {
                view.open_workspace_menu(id, Default::default(), window, cx);
                let actions = items(view);
                assert_eq!(
                    actions.contains(&WorkspaceMenuAction::Script(ScriptKind::Run)),
                    run,
                    "{id}"
                );
                assert_eq!(
                    actions.contains(&WorkspaceMenuAction::Script(ScriptKind::Setup)),
                    setup,
                    "{id}"
                );
                view.dismiss_menu(window, cx);
            }
        })
    });
}

/// An archive script is reviewed before removal, and declining it still
/// removes the checkout as its button says, through the ordinary request.
#[gpui::test]
fn an_untrusted_archive_script_is_asked_about_before_removal(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    crate::worktree_scripts::tests::write_scripts(
        dir.path(),
        "[scripts]\narchive = \"docker compose down\"\n",
    );
    let mut peer = crate::window::MockPeer::advertising(&["worktree.remove", "tab.create"]);
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            crate::worktree_scripts::tests::connect(view, &peer, cx);
            delete_with_scripts(view, dir.path(), window, cx);
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("dialog-archive-script").is_some());
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert!(view.menu.deletion.as_ref().unwrap().ready());
            view.submit_workspace_dialog(window, cx);
            // Nothing is removed while the question is open.
            assert!(view.menu.page.is_none() && view.removal.is_none());
            view.poll_worktree_script(window, cx);
            assert_eq!(view.menu.page, Some(crate::menu::Page::WorktreeScript));
            view.arm_worktree_script();
            view.skip_worktree_script(window, cx);
            assert!(view.removal.as_ref().unwrap().pending.is_some());
        })
    });
    let removal = peer.request();
    assert_eq!(removal["method"], "worktree.remove");
    assert_eq!(removal["params"]["workspace_id"], "w1");
    assert_eq!(removal["params"]["force"], false);
}

/// A trusted archive script removes nothing itself: its tab runs the script
/// and only then the pane's own `herdr worktree remove`.
#[gpui::test]
fn a_trusted_archive_script_runs_in_a_tab_instead_of_removing(cx: &mut gpui::TestAppContext) {
    use crate::worktree_scripts::{Trust, read_config};
    let dir = tempfile::tempdir().unwrap();
    crate::worktree_scripts::tests::write_scripts(
        dir.path(),
        "[scripts]\narchive = \"docker compose down\"\n",
    );
    let config = read_config(
        &sheprd_client::ConnectTarget::Local,
        dir.path().to_str().unwrap(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let mut peer = crate::window::MockPeer::advertising(&["worktree.remove", "tab.create"]);
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            crate::worktree_scripts::tests::connect(view, &peer, cx);
            cx.default_global::<Trust>()
                .grant(crate::worktree_scripts::Grant {
                    endpoint: view.endpoints[0].id.clone(),
                    repo_key: "repo/main".into(),
                    digest: config.digest.clone(),
                });
            delete_with_scripts(view, dir.path(), window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.submit_workspace_dialog(window, cx);
            assert!(view.menu.page.is_none() && view.removal.is_none());
        })
    });
    let tab = peer.request();
    assert_eq!(tab["method"], "tab.create");
    assert_eq!(tab["params"]["label"], "archive");
    assert_eq!(
        tab["params"]["env"]["HERDR_WORKTREE_SCRIPT"],
        "docker compose down"
    );
    assert_eq!(tab["params"]["env"]["HERDR_ROOT_PATH"], "/repo");
}

/// Creating a worktree starts its setup script, asking first, once Herdr
/// answers the background creation.
#[gpui::test]
fn a_created_worktree_offers_its_setup_script(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    crate::worktree_scripts::tests::write_scripts(dir.path(), "[scripts]\nsetup = \"npm ci\"\n");
    let mut peer = crate::window::MockPeer::advertising(&["worktree.create"]);
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            crate::worktree_scripts::tests::connect(view, &peer, cx);
            std::sync::Arc::make_mut(view.live.snapshot.as_mut().unwrap()).workspaces =
                sidebar::layout_tests::snapshot(7).workspaces;
            view.open_workspace_menu("w3", Default::default(), window, cx);
            view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
            view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
            view.submit_workspace_dialog(window, cx);
            assert!(view.menu.page.is_none());
        })
    });
    // The dialog lists checkouts on opening; Herdr takes one request at a time.
    let request = loop {
        let request = peer.request();
        let id = request["id"].as_str().unwrap().to_owned();
        if request["method"] == "worktree.create" {
            break request;
        }
        peer.respond("boot-v1", &id, &serde_json::json!({"id": id, "result": {}}));
    };
    let id = request["id"].as_str().unwrap().to_owned();
    let created = serde_json::json!({"id": id, "result":{"type":"worktree_created","workspace":{"workspace_id":"w6",
        "worktree":{"checkout_path":dir.path().to_str().unwrap(),"repo_root":"/repo","repo_key":"repo/main","repo_name":"main"}}}});
    peer.respond("boot-v1", &id, &created);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.creation_response = Some((id, Some(Ok(created))));
            view.poll_creations(window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.poll_worktree_script(window, cx);
            assert_eq!(view.menu.page, Some(crate::menu::Page::WorktreeScript));
            assert!(view.local_error.is_none());
        })
    });
}

/// A trusted setup script for a creation the user walked away from runs in
/// a tab opened behind them: neither the checkout nor its setup tab comes to
/// the front.
#[gpui::test]
fn a_setup_script_for_a_creation_the_user_left_runs_behind_them(cx: &mut gpui::TestAppContext) {
    use crate::worktree_scripts::{Grant, Trust, read_config};
    let dir = tempfile::tempdir().unwrap();
    crate::worktree_scripts::tests::write_scripts(dir.path(), "[scripts]\nsetup = \"npm ci\"\n");
    let config = read_config(
        &sheprd_client::ConnectTarget::Local,
        dir.path().to_str().unwrap(),
        &std::sync::atomic::AtomicBool::new(false),
    )
    .unwrap()
    .unwrap();
    let mut peer = crate::window::MockPeer::advertising(&["worktree.create", "tab.create"]);
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            crate::worktree_scripts::tests::connect(view, &peer, cx);
            std::sync::Arc::make_mut(view.live.snapshot.as_mut().unwrap()).workspaces =
                sidebar::layout_tests::snapshot(7).workspaces;
            cx.default_global::<Trust>().grant(Grant {
                endpoint: view.endpoints[0].id.clone(),
                repo_key: sidebar::layout_tests::REPO_KEY.into(),
                digest: config.digest.clone(),
            });
            view.open_workspace_menu("w3", Default::default(), window, cx);
            view.core_terminals.hub = crate::core_terminals::Hub::without_core_for_test();
            view.open_workspace_dialog(WorkspaceAction::NewWorktree, window, cx);
            view.submit_workspace_dialog(window, cx);
        })
    });
    let next = |peer: &mut crate::window::MockPeer, method: &str| loop {
        let request = peer.request();
        let id = request["id"].as_str().unwrap().to_owned();
        if request["method"] == method {
            break (id, request);
        }
        peer.respond("boot-v1", &id, &serde_json::json!({"id": id, "result": {}}));
    };
    let (id, _) = next(&mut peer, "worktree.create");
    let created = serde_json::json!({"id": id, "result":{"type":"worktree_created",
        "workspace":{"workspace_id":"w6","worktree":{"checkout_path":dir.path().to_str().unwrap(),
            "repo_root":"/repo","repo_key":sidebar::layout_tests::REPO_KEY,"repo_name":"main"}},
        "root_pane":{"pane_id":"p9"}}});
    peer.respond("boot-v1", &id, &created);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            std::sync::Arc::make_mut(view.live.snapshot.as_mut().unwrap()).focused_workspace_id =
                Some("elsewhere".into());
            view.live.creation_response = Some((id, Some(Ok(created))));
            view.poll_creations(window, cx);
            assert!(view.pending_navigation.is_none());
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| view.update(cx, |view, cx| view.poll_worktree_script(window, cx)));
    let (tab_id, tab) = next(&mut peer, "tab.create");
    assert_eq!(tab["params"]["label"], "setup");
    assert_eq!(tab["params"]["focus"], false);
    let answer = serde_json::json!({"result":{"type":"tab_created",
        "tab":{"tab_id":"w6:t9"},"root_pane":{"pane_id":"w6:p9"}}});
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.script_response = Some((tab_id, Some(Ok(answer))));
            view.poll_worktree_script(window, cx);
            assert!(view.worktree_script.is_none());
            assert!(
                view.pending_navigation.is_none(),
                "the setup tab stays behind"
            );
        })
    });
}

/// Finishing the archive-script check without finding one changes the line's
/// text in place instead of removing it, so the centered delete modal never
/// jumps or resizes.
#[gpui::test]
fn delete_dialog_keeps_its_size_when_no_archive_script_is_found(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.status = crate::state::ConnectionStatus::Connected;
            view.open_workspace_menu("w1", Default::default(), window, cx);
            view.menu.page = Some(crate::menu::Page::Dialog(WorkspaceAction::DeleteWorktree));
            view.menu.deletion = Some(Deletion::new(Some("list".into()), false));
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let pending_panel = cx.debug_bounds("menu-panel").unwrap();
    assert!(cx.debug_bounds("dialog-archive-script").is_some());

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.deletion = Some(Deletion {
                path: Some(dir.path().to_str().unwrap().into()),
                root: Some("/repo".into()),
                archive: ArchiveCheck::Reading,
                ..Deletion::new(None, false)
            });
            cx.notify();
        });
        window.draw(cx).clear(cx);
    });
    let checking_panel = cx.debug_bounds("menu-panel").unwrap();
    assert!(cx.debug_bounds("dialog-archive-script").is_some());
    assert_eq!(checking_panel, pending_panel);

    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.deletion.as_mut().unwrap().archive = ArchiveCheck::Unread;
            view.read_archive_script(cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let settled_panel = cx.debug_bounds("menu-panel").unwrap();
    assert!(cx.debug_bounds("dialog-archive-script").is_some());
    assert_eq!(settled_panel, checking_panel);
    assert!(cx.update(|_, cx| view.read(cx).menu.deletion.as_ref().unwrap().ready()));

    // A worktree.toml with only another script still settles to the same line.
    crate::worktree_scripts::tests::write_scripts(dir.path(), "[scripts]\nsetup = \"npm ci\"\n");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.menu.deletion.as_mut().unwrap().archive = ArchiveCheck::Unread;
            view.read_archive_script(cx);
        });
        window.draw(cx).clear(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("dialog-archive-script").is_some());
    assert_eq!(cx.debug_bounds("menu-panel").unwrap(), checking_panel);
}
