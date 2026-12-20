use super::*;
use crate::{
    browser::Location, core_terminals::panes::Panes, sidebar::layout_tests::fixture_window,
    worktree_landing::Remembered,
};
use sheprd_backend::TerminalId;

const ALL: Availability = Availability {
    herdr: true,
    core: true,
    tmux: TmuxState::Available,
    sheprd: SheprdState::Available,
};

#[test]
fn explicit_backend_wins_when_available_and_fails_when_not() {
    assert_eq!(
        pick(
            Some(TerminalBackend::Tmux),
            Some(TerminalBackend::Herdr),
            Counts {
                herdr: 5,
                core: 0,
                tmux: 0,
                sheprd: 0,
            },
            Some(TerminalBackend::Herdr),
            TerminalBackend::Herdr,
            ALL,
        ),
        Some(TerminalBackend::Tmux)
    );
    assert_eq!(
        pick(
            Some(TerminalBackend::Tmux),
            Some(TerminalBackend::Core),
            Counts::default(),
            None,
            TerminalBackend::Core,
            Availability {
                herdr: true,
                core: true,
                tmux: TmuxState::Unsupported,
                sheprd: SheprdState::Available,
            },
        ),
        None
    );
    // Explicit --backend tmux may retry when availability is Unknown or after
    // a transient failure (Unavailable), keeping both separate from Unsupported.
    for state in [TmuxState::Unknown, TmuxState::Unavailable] {
        assert_eq!(
            pick(
                Some(TerminalBackend::Tmux),
                Some(TerminalBackend::Core),
                Counts::default(),
                None,
                TerminalBackend::Core,
                Availability {
                    herdr: true,
                    core: true,
                    tmux: state,
                    sheprd: SheprdState::Available,
                },
            ),
            Some(TerminalBackend::Tmux)
        );
    }
}

#[test]
fn last_used_wins_over_most_used_when_available() {
    assert_eq!(
        pick(
            None,
            Some(TerminalBackend::Tmux),
            Counts {
                herdr: 4,
                core: 1,
                tmux: 0,
                sheprd: 0,
            },
            Some(TerminalBackend::Herdr),
            TerminalBackend::Core,
            ALL,
        ),
        Some(TerminalBackend::Tmux)
    );
    // When the last-used backend is unavailable on this host, fall through to
    // the most-used available backend.
    assert_eq!(
        pick(
            None,
            Some(TerminalBackend::Herdr),
            Counts {
                herdr: 10,
                core: 2,
                tmux: 5,
                sheprd: 0,
            },
            None,
            TerminalBackend::Core,
            Availability {
                herdr: false,
                core: true,
                tmux: TmuxState::Available,
                sheprd: SheprdState::Available,
            },
        ),
        Some(TerminalBackend::Tmux)
    );
    // Automatic choice does NOT select tmux when its availability is Unknown
    // or Unavailable, falling back to a working backend instead.
    let unknown_tmux = Availability {
        herdr: true,
        core: true,
        tmux: TmuxState::Unknown,
        sheprd: SheprdState::Available,
    };
    assert_eq!(
        pick(
            None,
            Some(TerminalBackend::Tmux),
            Counts::default(),
            None,
            TerminalBackend::Core,
            unknown_tmux,
        ),
        Some(TerminalBackend::Core)
    );
    assert!(unknown_tmux.needs_tmux_probe(
        None,
        Some(TerminalBackend::Tmux),
        Counts::default(),
        None,
        TerminalBackend::Core,
    ));
    // When Core is already last-used and available, no tmux probe is needed.
    assert!(!unknown_tmux.needs_tmux_probe(
        None,
        Some(TerminalBackend::Core),
        Counts::default(),
        None,
        TerminalBackend::Core,
    ));
    // Confirmed unavailable tmux never requests a probe and falls back cleanly.
    let no_tmux = Availability {
        herdr: true,
        core: false,
        tmux: TmuxState::Unavailable,
        sheprd: SheprdState::Unavailable,
    };
    assert!(!no_tmux.needs_tmux_probe(
        None,
        Some(TerminalBackend::Tmux),
        Counts::default(),
        None,
        TerminalBackend::Tmux,
    ));
    assert_eq!(
        pick(
            None,
            Some(TerminalBackend::Tmux),
            Counts::default(),
            None,
            TerminalBackend::Tmux,
            no_tmux,
        ),
        Some(TerminalBackend::Herdr)
    );
}

#[test]
fn most_used_wins_without_last_and_breaks_ties_predictably() {
    assert_eq!(
        pick(
            None,
            None,
            Counts {
                herdr: 1,
                core: 4,
                tmux: 2,
                sheprd: 0,
            },
            Some(TerminalBackend::Herdr),
            TerminalBackend::Herdr,
            ALL,
        ),
        Some(TerminalBackend::Core)
    );
    assert_eq!(
        pick(
            None,
            None,
            Counts {
                herdr: 1,
                core: 1,
                tmux: 3,
                sheprd: 0,
            },
            Some(TerminalBackend::Herdr),
            TerminalBackend::Core,
            ALL,
        ),
        Some(TerminalBackend::Tmux)
    );
    // Tie between Herdr 1 and Herdr 2 breaks in favor of caller's workspace.
    assert_eq!(
        pick(
            None,
            None,
            Counts {
                herdr: 2,
                core: 2,
                tmux: 0,
                sheprd: 0,
            },
            Some(TerminalBackend::Herdr),
            TerminalBackend::Core,
            ALL,
        ),
        Some(TerminalBackend::Herdr)
    );
    // Without a matching caller, tie breaks in favor of configured setting.
    assert_eq!(
        pick(
            None,
            None,
            Counts {
                herdr: 2,
                core: 0,
                tmux: 2,
                sheprd: 0,
            },
            None,
            TerminalBackend::Tmux,
            ALL,
        ),
        Some(TerminalBackend::Tmux)
    );
}

#[test]
fn empty_counts_fall_back_to_configured_then_available() {
    assert_eq!(
        pick(
            None,
            None,
            Counts::default(),
            None,
            TerminalBackend::Core,
            ALL,
        ),
        Some(TerminalBackend::Core)
    );
    assert_eq!(
        pick(
            None,
            None,
            Counts::default(),
            None,
            TerminalBackend::Herdr,
            Availability {
                herdr: false,
                core: true,
                tmux: TmuxState::Unavailable,
                sheprd: SheprdState::Unavailable,
            },
        ),
        Some(TerminalBackend::Core)
    );
    assert_eq!(
        pick(
            None,
            None,
            Counts::default(),
            None,
            TerminalBackend::Core,
            Availability {
                herdr: false,
                core: false,
                tmux: TmuxState::Unavailable,
                sheprd: SheprdState::Unavailable,
            },
        ),
        None
    );
    assert_eq!(
        pick(
            Some(TerminalBackend::Sheprd),
            None,
            Counts::default(),
            None,
            TerminalBackend::Core,
            ALL,
        ),
        Some(TerminalBackend::Sheprd)
    );
}

#[gpui::test]
fn counts_open_spaces_across_herdr_core_and_tmux(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            // Open two tmux spaces and one Herdr 2 space.
            let t_core = TerminalId::new("c1").unwrap();
            view.open_kept_workspace(
                Some("core"),
                std::path::Path::new("/src/core"),
                Location::core_terminal(Panes::single(t_core), false),
                window,
                cx,
            )
            .unwrap();
            let t_tmux_1 = TerminalId::new("tmux-00000000-0000-4000-8000-000000000001").unwrap();
            let t_tmux_2 = TerminalId::new("tmux-00000000-0000-4000-8000-000000000002").unwrap();
            view.open_kept_workspace(
                Some("tmux-1"),
                std::path::Path::new("/src/tmux1"),
                Location::core_terminal(Panes::single(t_tmux_1), false),
                window,
                cx,
            )
            .unwrap();
            view.open_kept_workspace(
                Some("tmux-2"),
                std::path::Path::new("/src/tmux2"),
                Location::core_terminal(Panes::single(t_tmux_2), false),
                window,
                cx,
            )
            .unwrap();

            let counts = view.space_backend_counts(0, cx);
            assert_eq!(
                counts,
                Counts {
                    herdr: 0,
                    core: 1,
                    tmux: 2,
                    sheprd: 0,
                }
            );
            let expected = if cfg!(feature = "tmux") {
                TerminalBackend::Tmux
            } else {
                TerminalBackend::Core
            };
            assert_eq!(view.space_backend_for(0, None, None, cx), Some(expected));

            // Remembering Herdr 2 overrides the most-used count.
            Remembered::record_space_backend(TerminalBackend::Core, cx);
            assert_eq!(
                view.space_backend_for(0, None, None, cx),
                Some(TerminalBackend::Core)
            );
        });
    });
}

#[gpui::test]
fn unprobed_and_unavailable_tmux_fall_back_to_working_backend(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            // Fresh host with no tmux tabs starts as Unknown (not Available) when
            // tmux is compiled in, or Unavailable when built without tmux.
            let initial = view.space_backend_availability(0, cx);
            assert_eq!(
                initial.tmux,
                if cfg!(feature = "tmux") {
                    TmuxState::Unknown
                } else {
                    TmuxState::Unsupported
                }
            );
            // User last used tmux locally, but this host has not confirmed tmux yet:
            // automatic pick must not blindly choose tmux, and signals a probe when
            // tmux is compiled in.
            Remembered::record_space_backend(TerminalBackend::Tmux, cx);
            assert_eq!(
                view.space_needs_tmux_probe(0, None, None, cx),
                cfg!(feature = "tmux")
            );
            assert_eq!(
                view.space_backend_for(0, None, None, cx),
                Some(TerminalBackend::Core)
            );

            // Recording a confirmed tmux failure suppresses automatic selection
            // (falling back to Herdr 2), while explicit --backend tmux may retry
            // when tmux is compiled in.
            view.core_terminals.record_tmux_state(&Host::Local, false);
            assert_eq!(
                view.space_backend_availability(0, cx).tmux,
                if cfg!(feature = "tmux") {
                    TmuxState::Unavailable
                } else {
                    TmuxState::Unsupported
                }
            );
            assert!(!view.space_needs_tmux_probe(0, None, None, cx));
            assert_eq!(
                view.space_backend_for(0, None, None, cx),
                Some(TerminalBackend::Core)
            );
            assert_eq!(
                view.space_backend_for(0, Some(TerminalBackend::Tmux), None, cx),
                cfg!(feature = "tmux").then_some(TerminalBackend::Tmux)
            );

            // Once the failure TTL expires, the host returns to Unknown so the
            // next automatic request re-probes after a transient outage.
            #[cfg(feature = "tmux")]
            {
                view.core_terminals
                    .expire_tmux_failure_for_test(&Host::Local);
                assert_eq!(
                    view.space_backend_availability(0, cx).tmux,
                    TmuxState::Unknown
                );
                assert!(view.space_needs_tmux_probe(0, None, None, cx));

                // Recording confirmed tmux availability enables automatic selection.
                view.core_terminals.record_tmux_state(&Host::Local, true);
                assert_eq!(
                    view.space_backend_availability(0, cx).tmux,
                    TmuxState::Available
                );
                assert!(!view.space_needs_tmux_probe(0, None, None, cx));
                assert_eq!(
                    view.space_backend_for(0, None, None, cx),
                    Some(TerminalBackend::Tmux)
                );
            }
        });
    });
}

#[gpui::test]
fn sheprd_availability_works_locally_and_on_supported_remote_hosts(cx: &mut gpui::TestAppContext) {
    use sheprd_client::ConnectTarget;

    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = fixture_window(window, cx);
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:box".into(),
            "Box".into(),
            ConnectTarget::Ssh {
                target: "box".into(),
                session: "default".into(),
            },
            true,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "wsl:Ubuntu".into(),
            "Ubuntu".into(),
            ConnectTarget::Wsl {
                distro: "Ubuntu".into(),
                session: "default".into(),
            },
            true,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "ssh:paused".into(),
            "Paused".into(),
            ConnectTarget::Ssh {
                target: "paused".into(),
                session: "default".into(),
            },
            false,
        ));
        view.endpoints.push(crate::endpoint::Endpoint::new(
            "demo:demo".into(),
            "Demo".into(),
            ConnectTarget::Demo {
                host: "demo".into(),
            },
            true,
        ));
        view
    });

    cx.update(|_, cx| {
        {
            let win = view.read(cx);
            assert_eq!(
                win.space_backend_availability(0, cx).sheprd,
                SheprdState::Available
            );
            // Unprobed remote SSH/WSL hosts start as Unknown (not Available) so
            // automatic space creation never picks missing remote Sheprd over Core,
            // while explicit --backend sheprd is still allowed.
            assert_eq!(
                win.space_backend_availability(1, cx).sheprd,
                SheprdState::Unknown
            );
            assert_eq!(
                win.space_backend_availability(2, cx).sheprd,
                SheprdState::Unknown
            );
            assert_eq!(
                win.space_backend_availability(3, cx).sheprd,
                SheprdState::Unsupported
            );
            assert_eq!(
                win.space_backend_availability(4, cx).sheprd,
                SheprdState::Unsupported
            );

            // Explicit --backend sheprd works locally and on supported remote hosts,
            // and is refused on paused or Demo hosts.
            assert_eq!(
                win.space_backend_for(0, Some(TerminalBackend::Sheprd), None, cx),
                Some(TerminalBackend::Sheprd)
            );
            assert_eq!(
                win.space_backend_for(1, Some(TerminalBackend::Sheprd), None, cx),
                Some(TerminalBackend::Sheprd)
            );
            assert_eq!(
                win.space_backend_for(2, Some(TerminalBackend::Sheprd), None, cx),
                Some(TerminalBackend::Sheprd)
            );
            assert_eq!(
                win.space_backend_for(3, Some(TerminalBackend::Sheprd), None, cx),
                None
            );
            assert_eq!(
                win.space_backend_for(4, Some(TerminalBackend::Sheprd), None, cx),
                None
            );
        }

        // Remembering Sheprd locally must NOT cause automatic remote creation
        // on an unconfirmed SSH host to pick Sheprd over working Core.
        Remembered::record_space_backend(TerminalBackend::Sheprd, cx);
        let win = view.read(cx);
        assert_eq!(
            win.space_backend_for(0, None, None, cx),
            Some(TerminalBackend::Sheprd)
        );
        assert_eq!(
            win.space_backend_for(1, None, None, cx),
            Some(TerminalBackend::Core)
        );
    });

    // Once the remote host is known to run Sheprd (e.g. an open sheprd-* tab),
    // automatic selection uses Sheprd there too.
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.core_terminals.show_on_host_for_test(
                crate::browser::TabId::test(77),
                Host::Remote(Scope::endpoint("ssh:box")),
                TerminalId::new("sheprd-remote-confirmed").unwrap(),
            );
            assert_eq!(
                view.space_backend_availability(1, cx).sheprd,
                SheprdState::Available
            );
            assert_eq!(
                view.space_backend_for(1, None, None, cx),
                Some(TerminalBackend::Sheprd)
            );
        });
    });
}
