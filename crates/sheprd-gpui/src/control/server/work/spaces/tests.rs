use super::*;
use crate::{sidebar::layout_tests::fixture_window, worktree_landing::Remembered};
use serde_json::json;
use sheprd_backend::{RunState, TerminalId, TerminalInfo};

fn terminal_info(id: &str, cwd: Option<&str>) -> TerminalInfo {
    TerminalInfo {
        id: TerminalId::new(id).unwrap(),
        name: None,
        title: None,
        cwd: cwd.map(PathBuf::from),
        foreground: None,
        reporter: None,
        state: RunState::Running,
        agent: sheprd_client::protocol::AgentStatus::Unknown,
        labels: Default::default(),
    }
}

#[test]
fn parses_herdr_workspace_created_and_filters_control_sequences() {
    let parsed = parse_herdr_created(&json!({
        "result": {
            "type": "workspace_created",
            "workspace": {
                "workspace_id": "w9",
                "label": "api",
                "cwd": "/work/api"
            },
            "root_pane": {
                "pane_id": "w9:p1"
            }
        }
    }))
    .unwrap();
    assert_eq!(parsed.workspace, "w9");
    assert_eq!(parsed.label.as_deref(), Some("api"));
    assert_eq!(parsed.path.as_deref(), Some("/work/api"));
    assert_eq!(parsed.pane.as_deref(), Some("w9:p1"));

    // Hostile OSC 52 / CSI escape sequences or oversized label/cwd are dropped.
    let hostile = parse_herdr_created(&json!({
        "result": {
            "type": "workspace_created",
            "workspace": {
                "workspace_id": "w9",
                "label": "\u{1b}]52;c;ZWFzdGVy\u{7}api",
                "cwd": "/work/\u{1b}[31mred"
            },
            "root_pane": {
                "pane_id": "w9:p1\u{1b}[2J"
            }
        }
    }))
    .unwrap();
    assert_eq!(hostile.workspace, "w9");
    assert_eq!(hostile.label, None);
    assert_eq!(hostile.path, None);
    assert_eq!(hostile.pane, None);

    // Oversized label is dropped.
    let long = "a".repeat(MAX_LABEL + 1);
    let oversized = parse_herdr_created(&json!({
        "result": {
            "type": "workspace_created",
            "workspace": { "workspace_id": "w9", "label": long }
        }
    }))
    .unwrap();
    assert_eq!(oversized.label, None);

    // Error text sanitizer strips OSC 52 / CSI control bytes and bounds length.
    let sanitized = sanitize_daemon_message("\u{1b}]52;c;Zm9v\u{7}bad\nline", 64);
    assert!(!sanitized.chars().any(char::is_control), "{sanitized:?}");
    assert!(sanitized.contains("bad line"), "{sanitized:?}");

    assert!(parse_herdr_created(&json!({"result": {"type": "other"}})).is_none());
    assert!(
        parse_herdr_created(&json!({
            "result": {"type": "workspace_created", "workspace": {"workspace_id": ""}}
        }))
        .is_none()
    );
}

#[test]
fn rejects_invalid_args_and_nonexistent_local_dir() {
    assert!(
        validate(CreateArgs {
            host: None,
            cwd: Some(String::new()),
            label: None,
            backend: None,
            focus: false,
        })
        .is_err()
    );
    assert!(
        validate(CreateArgs {
            host: None,
            cwd: None,
            label: Some("   ".into()),
            backend: None,
            focus: false,
        })
        .is_err()
    );
    assert!(
        validate(CreateArgs {
            host: None,
            cwd: None,
            label: Some("bad\nlabel".into()),
            backend: None,
            focus: false,
        })
        .is_err()
    );
    let missing = tempfile::tempdir().unwrap();
    let gone = missing.path().join("does-not-exist");
    assert!(check_local_directory(gone.to_str().unwrap()).is_err());
    assert!(check_local_directory(missing.path().to_str().unwrap()).is_ok());
}

#[gpui::test]
fn kept_space_waits_for_terminal_start_returns_pane_and_cleans_up_on_failure(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let dir = tempfile::tempdir().unwrap();
    let dir_str = dir.path().to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            view.core_terminals.pause_spawns_for_test();

            // Background Herdr 2 space parks until the terminal actually starts.
            let step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Core,
                    explicit: false,
                    cwd: Some(dir_str.clone()),
                    label: Some("api".into()),
                    focus: false,
                },
                window,
                cx,
            );
            let CreateStep::WaitingKept(wait) = step else {
                panic!("expected WaitingKept");
            };
            assert!(
                poll_kept(view, &wait, window, cx).is_none(),
                "must not reply before terminal starts"
            );
            view.finish_wanted_for_test(Ok(terminal_info("t42", Some(&dir_str))), window, cx);
            let Response::Work {
                reply: Reply::Space { space },
            } = poll_kept(view, &wait, window, cx).unwrap()
            else {
                panic!("expected created space");
            };
            assert_eq!(space.backend, TerminalBackend::Core);
            assert_eq!(space.label, "api");
            assert_eq!(space.path.as_deref(), Some(dir_str.as_str()));
            assert_eq!(space.pane.as_deref(), Some("core:t42"));
            assert!(view.is_kept_workspace(&space.workspace));
            assert_eq!(Remembered::space_backend(cx), None);

            // The returned pane key targets a new chat inside that background kept space.
            view.config.features.acp_chats = true;
            view.chats.program = crate::chat::Program::Found("/opt/herdr-acp".into());
            view.start_core_chat_beside(
                sheprd_chat_protocol::Agent::Claude,
                space.pane.as_deref().unwrap(),
                None,
                cx,
            )
            .unwrap();
            let (chat_backend, chat_workspace) = view.pop_wanted_tab_for_test().unwrap();
            assert_eq!(chat_backend, TerminalBackend::Core);
            assert_eq!(chat_workspace, space.workspace);

            // A failed terminal start returns Failed and cleans up the empty workspace.
            let fail_step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Core,
                    explicit: true,
                    cwd: Some(dir_str.clone()),
                    label: Some("broken".into()),
                    focus: false,
                },
                window,
                cx,
            );
            let CreateStep::WaitingKept(fail_wait) = fail_step else {
                panic!("expected WaitingKept");
            };
            let doomed = fail_wait.workspace.clone();
            assert!(view.is_kept_workspace(&doomed));
            view.finish_wanted_for_test(
                Err(sheprd_core_client::Error::Refused {
                    method: sheprd_core_client::Method::TerminalRun,
                    kind: Some("spawn_failed".into()),
                    message: "spawn\u{1b}[31m refused".into(),
                }),
                window,
                cx,
            );
            let Response::Error { code, message } =
                poll_kept(view, &fail_wait, window, cx).unwrap()
            else {
                panic!("expected failure response");
            };
            assert_eq!(code, ErrorCode::Failed);
            assert!(!message.chars().any(char::is_control), "{message:?}");
            assert!(
                !view.is_kept_workspace(&doomed),
                "failed space must be cleaned up"
            );
            assert_eq!(Remembered::space_backend(cx), None);

            // Explicit tmux space waits for spawn, returns its pane key, focuses, and remembers.
            #[cfg(feature = "tmux")]
            {
                let step = start_create(
                    view,
                    Plan {
                        endpoint_id: view.endpoints[0].id.clone(),
                        backend: TerminalBackend::Tmux,
                        explicit: true,
                        cwd: Some(dir_str.clone()),
                        label: Some("tmux-space".into()),
                        focus: true,
                    },
                    window,
                    cx,
                );
                let CreateStep::WaitingKept(tmux_wait) = step else {
                    panic!("expected WaitingKept for tmux");
                };
                let tmux_id = "tmux-00000000-0000-4000-8000-000000000099";
                view.finish_wanted_for_test(Ok(terminal_info(tmux_id, Some(&dir_str))), window, cx);
                let Response::Work {
                    reply: Reply::Space { space: tmux_space },
                } = poll_kept(view, &tmux_wait, window, cx).unwrap()
                else {
                    panic!("expected created tmux space");
                };
                assert_eq!(tmux_space.backend, TerminalBackend::Tmux);
                assert_eq!(
                    tmux_space.pane.as_deref(),
                    Some("core:tmux-00000000-0000-4000-8000-000000000099")
                );
                assert_eq!(view.kept_in_front(), Some(tmux_space.workspace.as_str()));
                assert_eq!(Remembered::space_backend(cx), Some(TerminalBackend::Tmux));
                let (plan, _) = prepare(
                    view,
                    &Caller::default(),
                    CreateArgs {
                        host: None,
                        cwd: None,
                        label: None,
                        backend: None,
                        focus: false,
                    },
                    cx,
                )
                .unwrap();
                assert_eq!(plan.backend, TerminalBackend::Tmux);
            }
        });
    });
}

#[gpui::test]
fn failed_kept_space_preserves_space_with_user_tabs_or_other_pending_starts(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    let dir = tempfile::tempdir().unwrap();
    let dir_str = dir.path().to_string_lossy().into_owned();
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            view.core_terminals.pause_spawns_for_test();

            // Case 1: user starts and opens another terminal tab in the space before the first fails.
            let step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Core,
                    explicit: false,
                    cwd: Some(dir_str.clone()),
                    label: Some("busy-tab".into()),
                    focus: false,
                },
                window,
                cx,
            );
            let CreateStep::WaitingKept(wait_with_tab) = step else {
                panic!("expected WaitingKept");
            };
            let user_tab = crate::browser::Store::update(cx, |store| {
                store.open(
                    wait_with_tab.scope.clone(),
                    &wait_with_tab.workspace,
                    Some(crate::browser::Location::core_terminal(
                        crate::core_terminals::panes::Panes::single(
                            TerminalId::new("t99").unwrap(),
                        ),
                        false,
                    )),
                    None,
                )
            });
            assert!(user_tab.is_some());
            view.finish_wanted_for_test(
                Err(sheprd_core_client::Error::Refused {
                    method: sheprd_core_client::Method::TerminalRun,
                    kind: Some("spawn_failed".into()),
                    message: "first shell failed".into(),
                }),
                window,
                cx,
            );
            let Response::Error { code, .. } = poll_kept(view, &wait_with_tab, window, cx).unwrap()
            else {
                panic!("expected failure response");
            };
            assert_eq!(code, ErrorCode::Failed);
            assert!(
                view.is_kept_workspace(&wait_with_tab.workspace),
                "space with user's tab must not be closed"
            );
            let still_open = cx
                .try_global::<crate::browser::Store>()
                .is_some_and(|store| {
                    store
                        .in_workspace(&wait_with_tab.scope, &wait_with_tab.workspace)
                        .next()
                        .is_some()
                });
            assert!(still_open, "user's tab must remain open");

            // Case 2: another terminal start is queued in the space before the first fails.
            let step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Core,
                    explicit: false,
                    cwd: Some(dir_str.clone()),
                    label: Some("busy-pending".into()),
                    focus: false,
                },
                window,
                cx,
            );
            let CreateStep::WaitingKept(wait_with_pending) = step else {
                panic!("expected WaitingKept");
            };
            assert!(view.start_on_provider(
                Purpose::Tab {
                    focus: false,
                    group: None,
                    scope: wait_with_pending.scope.clone(),
                    workspace: wait_with_pending.workspace.clone(),
                },
                Spawn::default(),
                None,
                Some(TerminalBackend::Core),
                cx,
            ));
            // Finish only the first (failed) start while the second remains queued.
            view.finish_wanted_for_test(
                Err(sheprd_core_client::Error::Refused {
                    method: sheprd_core_client::Method::TerminalRun,
                    kind: Some("spawn_failed".into()),
                    message: "first shell failed".into(),
                }),
                window,
                cx,
            );
            let Response::Error { code, .. } =
                poll_kept(view, &wait_with_pending, window, cx).unwrap()
            else {
                panic!("expected failure response");
            };
            assert_eq!(code, ErrorCode::Failed);
            assert!(
                view.is_kept_workspace(&wait_with_pending.workspace),
                "space with another pending start must not be closed"
            );
        });
    });
}

#[gpui::test]
fn creates_herdr_1_space_guards_concurrent_creation_slot_and_sanitizes_errors(
    cx: &mut gpui::TestAppContext,
) {
    use sheprd_client::{
        ConnectOptions, ConnectTarget, Stream, connect_with_connector,
        protocol::{endpoint::*, *},
    };
    use std::time::Duration;

    let (stream, mut server) = Stream::pair().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let client = connect_with_connector(
        ConnectTarget::Socket("/unused".into()),
        ConnectOptions::default(),
        true,
        move |_, _| Ok(stream),
    )
    .unwrap();
    assert!(matches!(
        read_message(&mut server, MAX_FRAME_SIZE).unwrap(),
        ClientMessage::EndpointControl { .. }
    ));
    let mut welcome: Value = serde_json::from_str(include_str!(
        "../../../../../../sheprd-protocol/tests/fixtures/endpoint-welcome-v1.json"
    ))
    .unwrap();
    welcome["methods"] = json!(["workspace.create", "workspace.focus", "worktree.create"]);
    let snapshot: ClientShellSnapshot = serde_json::from_str(include_str!(
        "../../../../../../sheprd-protocol/tests/fixtures/endpoint-snapshot-v1.json"
    ))
    .unwrap();
    for (kind, data) in [
        (ENDPOINT_WELCOME_KIND, welcome.to_string()),
        (
            ENDPOINT_SNAPSHOT_KIND,
            serde_json::to_string(&snapshot).unwrap(),
        ),
    ] {
        write_message(
            &mut server,
            &ServerMessage::EndpointControl {
                kind: kind.into(),
                data,
            },
            MAX_GRAPHICS_FRAME_SIZE,
        )
        .unwrap();
    }
    let connected = client.events.recv_timeout(Duration::from_secs(3)).unwrap();
    let snapshot_event = client.events.recv_timeout(Duration::from_secs(3)).unwrap();

    let (view, cx) = cx.add_window_view(fixture_window);
    let mut wait = cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            view.live.apply(connected);
            view.live.apply(snapshot_event);
            view.live.local_daemon_peer = true;
            view.endpoints[0].connection.handle = Some(client.handle.clone());
            *view.endpoints[0].connection.inbox.lock().unwrap() = view.live.clone();
            let step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Herdr,
                    explicit: true,
                    cwd: Some("/work/demo".into()),
                    label: Some("demo".into()),
                    focus: false,
                },
                window,
                cx,
            );
            // Concurrent creation on the same host (including worktree.create and
            // a second space create) is refused through Creations::waiting_on
            // rather than overwriting the shared creation_response slot.
            assert!(view.creations.waiting_on(&view.endpoints[0].id));
            let second = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Herdr,
                    explicit: false,
                    cwd: None,
                    label: None,
                    focus: false,
                },
                window,
                cx,
            );
            assert!(matches!(
                second,
                CreateStep::Done(Response::Error {
                    code: ErrorCode::Busy,
                    ..
                })
            ));
            match step {
                CreateStep::WaitingHerdr(wait) => wait,
                CreateStep::Done(other) => panic!("expected WaitingHerdr, got {other:?}"),
                CreateStep::WaitingKept(_) => panic!("expected WaitingHerdr"),
            }
        })
    });

    let ClientMessage::ClientShellEndpointRequest { request, .. } =
        read_message(&mut server, MAX_FRAME_SIZE).unwrap()
    else {
        panic!("expected daemon request");
    };
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["method"], Method::WorkspaceCreate.as_str());
    assert_eq!(
        request["params"],
        json!({
            "cwd": "/work/demo",
            "label": "demo",
            "focus": false,
            "trust_repository": false,
        })
    );
    let id = request["id"].as_str().unwrap();
    let reply = json!({
        "id": id,
        "result": {
            "type": "workspace_created",
            "workspace": {
                "workspace_id": "w9",
                "label": "demo",
                "cwd": "/work/demo"
            },
            "root_pane": {
                "pane_id": "w9:p1"
            }
        }
    });
    write_message(
        &mut server,
        &ServerMessage::ClientShellEndpointResponseChunk {
            boot_id: snapshot.boot_id.clone(),
            request_id: id.into(),
            final_chunk: true,
            data: serde_json::to_vec(&reply).unwrap(),
        },
        MAX_GRAPHICS_FRAME_SIZE,
    )
    .unwrap();
    let answered = loop {
        let event = client.events.recv_timeout(Duration::from_secs(3)).unwrap();
        if matches!(event, sheprd_client::ClientEvent::Response { .. }) {
            break event;
        }
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let live = {
                let mut inbox = view.endpoints[0].connection.inbox.lock().unwrap();
                inbox.apply(answered);
                inbox.clone()
            };
            view.live = live;
            let response = poll_herdr(view, &mut wait, cx).unwrap();
            let Response::Work {
                reply: Reply::Space { space },
            } = response
            else {
                panic!("expected Space reply, got {response:?}");
            };
            assert_eq!(space.host, "local");
            assert_eq!(space.workspace, "w9");
            assert_eq!(space.backend, TerminalBackend::Herdr);
            assert_eq!(space.label, "demo");
            assert_eq!(space.path.as_deref(), Some("/work/demo"));
            assert_eq!(space.pane.as_deref(), Some("w9:p1"));
            assert_eq!(Remembered::space_backend(cx), Some(TerminalBackend::Herdr));
            assert!(
                !view.creations.waiting_on(&view.endpoints[0].id),
                "settling wait must release the creation claim"
            );
        });
    });

    // Dropping an unsettled HerdrWait releases both the creation claim and slot immediately.
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            let step = start_create(
                view,
                Plan {
                    endpoint_id: view.endpoints[0].id.clone(),
                    backend: TerminalBackend::Herdr,
                    explicit: false,
                    cwd: None,
                    label: None,
                    focus: false,
                },
                window,
                cx,
            );
            let CreateStep::WaitingHerdr(abandoned) = step else {
                panic!("expected WaitingHerdr");
            };
            assert!(view.creations.waiting_on(&view.endpoints[0].id));
            drop(abandoned);
            assert!(
                !view.creations.waiting_on(&view.endpoints[0].id),
                "dropping unsettled wait must release the creation claim"
            );
            assert!(
                view.endpoints[0]
                    .connection
                    .inbox
                    .lock()
                    .unwrap()
                    .creation_response
                    .is_none(),
                "dropping unsettled wait must release the creation slot"
            );
        });
    });
    client.handle.disconnect();
}

#[gpui::test]
fn prepare_or_probe_checks_unknown_tmux_and_falls_back_when_unavailable(
    cx: &mut gpui::TestAppContext,
) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.live.snapshot = None;
            view.live.missing_installation = true;
            Remembered::record_space_backend(TerminalBackend::Tmux, cx);

            let args = CreateArgs {
                host: None,
                cwd: None,
                label: None,
                backend: None,
                focus: false,
            };
            let original_id = view.endpoints[0].id.clone();
            let first = prepare_or_probe(view, &Caller::default(), &args, cx).unwrap();
            #[cfg(feature = "tmux")]
            {
                let PrepareResult::NeedTmuxProbe { target, .. } = first else {
                    panic!("unknown tmux availability must trigger an off-UI-thread probe");
                };
                assert_eq!(target.endpoint_id, original_id);

                // Even if the user switches hosts while the probe runs, completing
                // preparation with the captured target stays on the original host.
                view.endpoints.push(crate::endpoint::Endpoint::new(
                    "other-host".into(),
                    "Other".into(),
                    sheprd_client::ConnectTarget::Ssh {
                        target: "other".into(),
                        session: "default".into(),
                    },
                    true,
                ));
                view.selected_endpoint = 1;
                view.core_terminals.record_tmux_state(&Host::Local, false);
                let (plan, _) = prepare_for_target(view, target, args.clone(), cx).unwrap();
                assert_eq!(plan.endpoint_id, original_id);
                assert_eq!(plan.backend, TerminalBackend::Core);
                view.selected_endpoint = 0;
                view.endpoints.pop();
            }
            #[cfg(not(feature = "tmux"))]
            {
                assert_eq!(original_id, view.endpoints[0].id);
                assert!(matches!(
                    first,
                    PrepareResult::Ready { plan, .. } if plan.backend == TerminalBackend::Core
                ));
            }

            // Once the probe confirms tmux is unavailable on this host, prepare
            // falls back to Herdr 2 without probing again.
            view.core_terminals.record_tmux_state(&Host::Local, false);
            let after_failure = prepare_or_probe(view, &Caller::default(), &args, cx).unwrap();
            assert!(matches!(
                after_failure,
                PrepareResult::Ready { plan, .. } if plan.backend == TerminalBackend::Core
            ));
        });
    });
}

/// `space create --host` and `chat new --new-space --host` take the space to
/// the named host, starting in its default folder rather than the caller's;
/// naming the caller's own host changes nothing.
#[gpui::test]
fn a_named_host_takes_the_space_there(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.endpoints.push(crate::endpoint::Endpoint::new(
                "studio".into(),
                "Studio".into(),
                sheprd_client::ConnectTarget::Ssh {
                    target: "studio.invalid".into(),
                    session: "default".into(),
                },
                true,
            ));
            let (index, target) = capture_target(view, &Caller::default(), Some("studio")).unwrap();
            assert_eq!(index, 1);
            assert_eq!(target.endpoint_id, "studio");
            assert!(target.caller_ws.is_none() && target.default_cwd.is_none());
            // A label works, ignoring case.
            let (index, _) = capture_target(view, &Caller::default(), Some("STUDIO")).unwrap();
            assert_eq!(index, 1);
            let own = view.endpoints[0].id.clone();
            let (index, _) = capture_target(view, &Caller::default(), Some(&own)).unwrap();
            assert_eq!(index, 0, "the caller's own host, as without --host");
            let Err(Response::Error { code, message }) =
                capture_target(view, &Caller::default(), Some("nowhere"))
            else {
                panic!("an unknown host is refused");
            };
            assert_eq!(code, ErrorCode::NotFound);
            assert!(message.contains("Studio (studio)"), "{message}");
        })
    });
}
