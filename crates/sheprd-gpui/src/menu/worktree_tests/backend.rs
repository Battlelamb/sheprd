use super::*;
use sheprd_backend::WorktreeBackend as Backend;

#[gpui::test]
fn worktree_backend_clicks_are_scoped_to_the_dialog(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    cx.update(|_, cx| view.update(cx, |view, _| view.config.features.acp_chats = true));
    open_dialog(&view, cx, false, Tab::New);
    let selected = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).worktree_backend());
    assert_eq!(selected(cx), Backend::CORE);
    let mut expected = vec![Backend::CORE, Backend::SHEPRD, Backend::T3];
    if cfg!(feature = "tmux") {
        expected.push(Backend::TMUX);
    }
    cx.update(|_, cx| assert!(view.read(cx).dialog_backends().eq(expected)));
    assert!(cx.debug_bounds("worktree-backend-Herdr").is_some());
    assert!(cx.debug_bounds("worktree-backend-Herdr 1").is_none());
    assert!(cx.debug_bounds("worktree-backend-Herdr 2").is_none());
    assert!(cx.debug_bounds("worktree-backend-hint").is_none());
    assert!(cx.debug_bounds("worktree-backend-Sheprd").is_some());
    // A build without tmux does not show the choice at all.
    assert_eq!(
        cx.debug_bounds("worktree-backend-tmux").is_some(),
        cfg!(feature = "tmux")
    );
    for (choice, selector) in [
        (Backend::SHEPRD, "worktree-backend-Sheprd"),
        (Backend::T3, "worktree-backend-T3 Code"),
        (Backend::TMUX, "worktree-backend-tmux"),
        (Backend::CORE, "worktree-backend-Herdr"),
    ] {
        if choice == Backend::TMUX && !cfg!(feature = "tmux") {
            continue;
        }
        let tile = cx.debug_bounds(selector).unwrap();
        cx.simulate_click(tile.center(), gpui::Modifiers::none());
        draw(cx);
        assert_eq!(selected(cx), choice);
    }
    let t3 = cx.debug_bounds("worktree-backend-T3 Code").unwrap();
    cx.simulate_click(t3.center(), gpui::Modifiers::none());
    open_dialog(&view, cx, false, Tab::New);
    assert_eq!(selected(cx), Backend::CORE);
}

#[gpui::test]
fn worktree_backend_only_uses_daemon_paths_on_the_verified_host(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    open_dialog(&view, cx, false, Tab::New);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            assert_eq!(
                view.creation_checkout().unwrap(),
                sidebar::layout_tests::REPO_KEY.trim_end_matches("/.git")
            );
            view.live.local_daemon_peer = false;
            assert!(view.creation_checkout().is_err());
        })
    });
}

#[gpui::test]
fn the_backend_last_created_on_is_offered_next_time(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    open_dialog(&view, cx, false, Tab::New);
    let selected = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).worktree_backend());
    let remembered = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| crate::worktree_landing::Remembered::backend(cx))
    };
    let submit = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| view.update(cx, |view, cx| view.submit_workspace_dialog(window, cx)))
    };
    // Old preferences for Herdr 1 upgrade automatically on a capable host.
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.menu.worktree.as_mut().unwrap().last_backend = Some(Backend::HERDR);
        });
    });
    assert_eq!(selected(cx), Backend::CORE);
    // Simulate the same selection on a Herdr 1-only host.
    let original = cx.update(|_, cx| {
        view.update(cx, |view, _| {
            std::mem::replace(
                &mut view.core_terminals.hub,
                crate::core_terminals::Hub::without_core_for_test(),
            )
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("worktree-backend-hint").is_some());
    assert_eq!(selected(cx), Backend::HERDR);
    submit(cx);
    assert!(cx.update(|_, cx| view.read(cx).menu.error.is_some()));
    assert_eq!(remembered(cx), None);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.core_terminals.hub = original;
            view.config.features.acp_chats = true;
        })
    });
    open_dialog(&view, cx, false, Tab::New);
    assert_eq!(selected(cx), Backend::CORE);
    submit(cx);
    cx.update(|_, cx| {
        let view = view.read(cx);
        assert!(view.menu.error.is_none(), "{:?}", view.menu.error);
        assert!(view.menu.creation.is_some());
    });
    assert_eq!(remembered(cx), Some(Backend::CORE));
    open_dialog(&view, cx, false, Tab::New);
    assert_eq!(selected(cx), Backend::CORE);
    // A choice in the dialog still wins over the remembered one.
    let t3 = cx.debug_bounds("worktree-backend-T3 Code").unwrap();
    cx.simulate_click(t3.center(), gpui::Modifiers::none());
    assert_eq!(selected(cx), Backend::T3);
    assert_eq!(remembered(cx), Some(Backend::CORE));
}

#[gpui::test]
fn a_remembered_backend_the_host_cannot_run_falls_back(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    let selected = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).worktree_backend());
    cx.update(|_, cx| {
        crate::worktree_landing::Remembered::record_backend(Backend::T3, cx);
        view.update(cx, |view, _| view.config.features.acp_chats = false);
    });
    // T3 Code needs chats, so the dialog defaults to Herdr.
    open_dialog(&view, cx, false, Tab::New);
    assert_eq!(selected(cx), Backend::CORE);
    assert!(cx.debug_bounds("worktree-backend-T3 Code").is_none());
    cx.update(|_, cx| view.update(cx, |view, _| view.config.features.acp_chats = true));
    open_dialog(&view, cx, false, Tab::New);
    assert_eq!(selected(cx), Backend::T3);
    // A computer without Herdr 1 cannot create on it.
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            assert!(view.worktree_backend_serves(Backend::HERDR, None));
            view.live.missing_installation = true;
            assert!(!view.worktree_backend_serves(Backend::HERDR, None));
            assert!(view.worktree_backend_serves(Backend::CORE, None));
            assert_eq!(
                view.worktree_backend_serves(Backend::TMUX, None),
                cfg!(feature = "tmux")
            );
        })
    });
}

#[gpui::test]
fn cli_worktree_backend_prefers_newer_space_backend_while_preserving_t3(
    cx: &mut gpui::TestAppContext,
) {
    use crate::worktree_landing::Remembered;
    use sheprd_backend::TerminalBackend;
    use sheprd_session::Keeper;

    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.update(|_, cx| {
        // Worktree on Herdr 1 followed by space on Herdr 2 -> Herdr 2 wins.
        Remembered::record_backend(Backend::HERDR, cx);
        Remembered::record_space_backend(TerminalBackend::Core, cx);
        view.update(cx, |view, cx| {
            assert_eq!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::Herdr1, cx),
                Backend::CORE
            );
        });
        // Worktree on T3 followed by space on Herdr 2 -> T3 is preserved for worktrees
        // when ACP chats are enabled, while falling back to Herdr 2 when disabled.
        Remembered::record_backend(Backend::T3, cx);
        Remembered::record_space_backend(TerminalBackend::Core, cx);
        view.update(cx, |view, cx| {
            view.config.features.acp_chats = true;
            assert_eq!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::Herdr1, cx),
                Backend::T3
            );
            view.config.features.acp_chats = false;
            assert_eq!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::Herdr1, cx),
                Backend::CORE
            );
        });
        // Remembered tmux on an unprobed host asks for a tmux probe instead of
        // silently skipping tmux forever; once confirmed available, tmux wins;
        // once confirmed unavailable, it falls back cleanly until failure expires.
        Remembered::record_backend(Backend::TMUX, cx);
        Remembered::record_space_backend(TerminalBackend::Tmux, cx);
        view.update(cx, |view, cx| {
            assert_eq!(
                view.cli_worktree_needs_tmux_probe(view.selected_endpoint, Keeper::Herdr1, cx),
                cfg!(feature = "tmux")
            );
            view.core_terminals
                .record_tmux_state(&crate::core_terminals::Host::Local, false);
            assert!(!view.cli_worktree_needs_tmux_probe(
                view.selected_endpoint,
                Keeper::Herdr1,
                cx
            ));
            assert_ne!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::Herdr1, cx),
                Backend::TMUX
            );
            #[cfg(feature = "tmux")]
            {
                view.core_terminals
                    .expire_tmux_failure_for_test(&crate::core_terminals::Host::Local);
                assert!(view.cli_worktree_needs_tmux_probe(
                    view.selected_endpoint,
                    Keeper::Herdr1,
                    cx
                ));
                view.core_terminals
                    .record_tmux_state(&crate::core_terminals::Host::Local, true);
                assert!(!view.cli_worktree_needs_tmux_probe(
                    view.selected_endpoint,
                    Keeper::Herdr1,
                    cx
                ));
                assert_eq!(
                    view.cli_worktree_backend(view.selected_endpoint, Keeper::Herdr1, cx),
                    Backend::TMUX
                );
            }
        });
    });
}

#[gpui::test]
fn sheprd_backend_is_offered_locally_without_starting_the_daemon(cx: &mut gpui::TestAppContext) {
    use crate::core_terminals::Host;
    use sheprd_backend::TerminalBackend;

    let (view, cx) = cx.add_window_view(sidebar::layout_tests::fixture_window);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));

    // Offering Sheprd in the local Create Worktree picker must not require
    // terminal_backend == Sheprd or a pre-connected daemon, and must leave
    // sheprd_hub strictly Idle while populating or interacting with the picker.
    for default_backend in [TerminalBackend::Core, TerminalBackend::Herdr] {
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                view.config.terminal_backend = default_backend;
            });
        });
        open_dialog(&view, cx, false, Tab::New);
        cx.update(|_, cx| {
            let view = view.read(cx);
            assert!(view.core_terminals.sheprd_hub_idle());
            assert!(!view.core_terminals.sheprd_connected(&Host::Local));
            let offered: Vec<_> = view.dialog_backends().collect();
            assert!(offered.contains(&Backend::SHEPRD));
        });

        {
            use crate::menu::worktree_backend::installed::Probe;

            let tile = cx.debug_bounds("worktree-backend-Sheprd").unwrap();
            cx.simulate_click(tile.center(), gpui::Modifiers::none());
            draw(cx);
            cx.update(|_, cx| {
                let view = view.read(cx);
                assert_eq!(view.worktree_backend(), Backend::SHEPRD);
                assert_eq!(view.config.terminal_backend, default_backend);
                assert!(
                    view.core_terminals.sheprd_hub_idle(),
                    "selecting Sheprd in the dialog must not start the daemon before creation"
                );
            });

            // Respect the read-only installed probe: hide Sheprd when sheprd-acp is absent,
            // and offer it when present while keeping the daemon hub Idle.
            cx.update(|_, cx| {
                view.update(cx, |view, _| {
                    let target = view.endpoints[0].connection.target.clone();
                    let form = view.menu.worktree.as_mut().unwrap();
                    form.backend_probe =
                        Some(Probe::fixture_with_sheprd(target.clone(), true, false));
                    assert!(!view.dialog_backends().any(|b| b == Backend::SHEPRD));

                    let form = view.menu.worktree.as_mut().unwrap();
                    form.backend_probe = Some(Probe::fixture_with_sheprd(target, true, true));
                    assert!(view.dialog_backends().any(|b| b == Backend::SHEPRD));
                    assert!(view.core_terminals.sheprd_hub_idle());
                });
            });
        }
    }
}

#[gpui::test]
fn sheprd_backend_serves_supported_remote_hosts_and_probe_parses_sheprd(
    cx: &mut gpui::TestAppContext,
) {
    use crate::menu::worktree_backend::installed::{
        Probe, parse_remote_probe, remote_probe_script,
    };
    use sheprd_client::ConnectTarget;

    // The remote probe script must stay strictly read-only (never executing
    // sheprd-acp or starting any daemon) while probing `~/.herdr/bin`, bundle
    // paths, and `PATH`.
    let script = remote_probe_script();
    assert!(script.contains("$HOME/.herdr/bin/sheprd-acp"));
    assert!(script.contains("command -v sheprd-acp"));
    assert!(script.contains("echo sheprd"));
    assert!(!script.contains("multiplex"));
    assert!(!script.contains("daemon"));
    assert!(!script.contains("exec "));

    let with_sheprd = parse_remote_probe(b"core\nsheprd\nt3\ntmux\n");
    assert_eq!(with_sheprd.core, Some(true));
    assert!(with_sheprd.sheprd);
    assert!(with_sheprd.t3);
    assert!(with_sheprd.tmux);

    let without_sheprd = parse_remote_probe(b"core\ntmux\n");
    assert_eq!(without_sheprd.core, Some(true));
    assert!(!without_sheprd.sheprd);
    assert!(!without_sheprd.t3);
    assert!(without_sheprd.tmux);

    // Verify worktree_backend_serves for SSH, WSL, Socket, and Demo remote hosts.
    let ssh_target = ConnectTarget::Ssh {
        target: "devbox".into(),
        session: "default".into(),
    };
    let wsl_target = ConnectTarget::Wsl {
        distro: "Ubuntu".into(),
        session: "default".into(),
    };
    let paused_ssh = ConnectTarget::Ssh {
        target: "paused".into(),
        session: "default".into(),
    };
    let demo_target = ConnectTarget::Demo {
        host: "demo".into(),
    };

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = sidebar::layout_tests::fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:devbox".into(),
            "Devbox".into(),
            ssh_target.clone(),
            true,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "wsl:Ubuntu".into(),
            "Ubuntu".into(),
            wsl_target.clone(),
            true,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:paused".into(),
            "Paused".into(),
            paused_ssh.clone(),
            false,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "demo:demo".into(),
            "Demo".into(),
            demo_target.clone(),
            true,
        ));
        view
    });

    open_dialog(&view, cx, false, Tab::New);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            // SSH remote: served, and dialog obeys probe without connecting daemon.
            view.selected_endpoint = 1;
            assert!(view.worktree_backend_serves(Backend::SHEPRD, None));
            let form = view.menu.worktree.as_mut().unwrap();
            form.backend_probe = Some(Probe::fixture_with_sheprd(ssh_target.clone(), true, false));
            assert!(!view.dialog_backends().any(|b| b == Backend::SHEPRD));
            let form = view.menu.worktree.as_mut().unwrap();
            form.backend_probe = Some(Probe::fixture_with_sheprd(ssh_target.clone(), true, true));
            assert!(view.dialog_backends().any(|b| b == Backend::SHEPRD));
            assert!(view.core_terminals.sheprd_hub_idle());

            // WSL remote: served.
            view.selected_endpoint = 2;
            assert!(view.worktree_backend_serves(Backend::SHEPRD, None));

            // Paused remote and Demo targets cannot run Sheprd: not served.
            view.selected_endpoint = 3;
            assert!(!view.worktree_backend_serves(Backend::SHEPRD, None));
            view.selected_endpoint = 4;
            assert!(!view.worktree_backend_serves(Backend::SHEPRD, None));
        });
    });

    // Locally remembered or globally configured Sheprd must not force automatic
    // CLI worktree creation onto an unconfirmed SSH host that only has Core;
    // once that remote host has a confirmed sheprd-* tab, Sheprd is selected.
    cx.update(|_, cx| {
        use crate::worktree_landing::Remembered;
        use sheprd_backend::{TerminalBackend, TerminalId};
        use sheprd_session::Keeper;

        Remembered::record_space_backend(TerminalBackend::Sheprd, cx);
        view.update(cx, |view, cx| {
            view.config.terminal_backend = TerminalBackend::Sheprd;
            view.selected_endpoint = 1;
            view.live.missing_installation = true;
            assert_eq!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::App, cx),
                Backend::CORE
            );

            view.core_terminals.show_on_host_for_test(
                crate::browser::TabId::test(88),
                crate::core_terminals::Host::Remote(crate::browser::Scope::endpoint("ssh:devbox")),
                TerminalId::new("sheprd-devbox-1").unwrap(),
            );
            assert_eq!(
                view.cli_worktree_backend(view.selected_endpoint, Keeper::App, cx),
                Backend::SHEPRD
            );
        });
    });
}
