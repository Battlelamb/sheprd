use super::*;
use gpui::AppContext;
use sheprd_client::agent_manage::{Error, update::UpdateMethod};
use std::sync::Mutex;

fn test_window_id(cx: &mut App) -> EntityId {
    cx.new(|_| ()).entity_id()
}

#[gpui::test]
fn update_agent_sets_updating_synchronously_and_records_outcome(cx: &mut gpui::TestAppContext) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);

    let window_id = cx.update(|cx| {
        let window_id = test_window_id(cx);
        let mut service = CliUpdater::new(true, Instant::now());
        service.runner = Arc::new(move |agent, mode| {
            recorded.lock().unwrap().push((agent, mode));
            Ok(UpdateOutcome::Updated {
                agent,
                previous: Some("0.174.0".into()),
                current: Some("0.178.0".into()),
                method: UpdateMethod::Mise {
                    tool: "codex".into(),
                },
            })
        });
        cx.set_global(service);

        assert!(CliUpdater::update_agent(Agent::Codex, cx));
        // Immediate synchronous pending state before any background await.
        assert!(CliUpdater::is_running(cx));
        let entry = CliUpdater::entry(Agent::Codex, cx).unwrap();
        assert!(matches!(entry.stage, CliUpdateStage::Updating { .. }));
        // Double submission while pending is prevented.
        assert!(!CliUpdater::update_agent(Agent::Claude, cx));
        window_id
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        assert_eq!(
            *calls.lock().unwrap(),
            vec![(Agent::Codex, UpdateMode::Manual)]
        );
        let entry = CliUpdater::entry(Agent::Codex, cx).unwrap();
        assert_eq!(
            entry.stage,
            CliUpdateStage::Updated {
                previous: Some("0.174.0".into()),
                current: Some("0.178.0".into()),
                method: "mise".into(),
            }
        );
        let (changed, notices) =
            CliUpdater::poll_from_window(window_id, true, HashSet::new(), Instant::now(), cx);
        assert!(changed);
        assert_eq!(
            notices,
            vec![UpdatedCliNotice {
                agent: Agent::Codex,
                version: Some("0.178.0".into()),
            }]
        );
    });
}

#[gpui::test]
fn failure_clears_running_preserves_error_and_reports_change_on_poll(
    cx: &mut gpui::TestAppContext,
) {
    let window_id = cx.update(|cx| {
        let window_id = test_window_id(cx);
        let mut service = CliUpdater::new(false, Instant::now());
        service.runner = Arc::new(|_, _| Err(Error::UpdateFailed("network unreachable".into())));
        cx.set_global(service);
        assert!(CliUpdater::update_agent(Agent::Claude, cx));
        // Consume the initial `Updating` revision so we verify completion reports
        // a fresh change even when no success notice is emitted.
        let (changed, notices) =
            CliUpdater::poll_from_window(window_id, false, HashSet::new(), Instant::now(), cx);
        assert!(changed);
        assert!(notices.is_empty());
        window_id
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        let entry = CliUpdater::entry(Agent::Claude, cx).unwrap();
        assert_eq!(
            entry.stage,
            CliUpdateStage::Failed {
                message: "update failed: network unreachable".into(),
            }
        );
        let (changed, notices) =
            CliUpdater::poll_from_window(window_id, false, HashSet::new(), Instant::now(), cx);
        assert!(changed);
        assert!(notices.is_empty());
    });
}

#[gpui::test]
fn auto_pass_waits_for_startup_delay_uses_background_mode_and_skips_busy_agents(
    cx: &mut gpui::TestAppContext,
) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let ran_bg = Arc::clone(&ran);
    let started = Instant::now();

    cx.update(|cx| {
        let window_id = test_window_id(cx);
        let mut service = CliUpdater::new(true, started);
        service.discover = Arc::new(|| vec![Agent::Claude, Agent::Codex, Agent::Antigravity]);
        service.runner = Arc::new(move |agent, mode| {
            ran_bg.lock().unwrap().push((agent, mode));
            Ok(UpdateOutcome::UpToDate {
                agent,
                version: Some("1.0.0".into()),
                method: UpdateMethod::SelfUpdate {
                    program: "/usr/local/bin/agent".into(),
                    args: vec!["update".into()],
                },
            })
        });
        cx.set_global(service);

        // Before STARTUP_DELAY, nothing runs.
        let busy = HashSet::from([Agent::Claude]);
        assert!(
            CliUpdater::poll_from_window(window_id, true, busy.clone(), started, cx)
                .1
                .is_empty()
        );
        assert!(!CliUpdater::is_running(cx));

        // When disabled, nothing runs even past STARTUP_DELAY.
        assert!(
            CliUpdater::poll_from_window(
                window_id,
                false,
                busy.clone(),
                started + STARTUP_DELAY,
                cx,
            )
            .1
            .is_empty()
        );
        assert!(!CliUpdater::is_running(cx));

        // Enabled and past STARTUP_DELAY starts pass and skips busy Claude.
        assert!(
            CliUpdater::poll_from_window(window_id, true, busy, started + STARTUP_DELAY, cx)
                .1
                .is_empty()
        );
        assert!(CliUpdater::is_running(cx));
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        assert_eq!(
            *ran.lock().unwrap(),
            vec![
                (Agent::Codex, UpdateMode::Background),
                (Agent::Antigravity, UpdateMode::Background),
            ]
        );
    });
}

#[gpui::test]
fn auto_pass_rechecks_busy_state_before_each_subsequent_agent(cx: &mut gpui::TestAppContext) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let ran_bg = Arc::clone(&ran);
    let started = Instant::now();

    cx.update(|cx| {
        let window_id = test_window_id(cx);
        let mut service = CliUpdater::new(true, started - STARTUP_DELAY);
        service.discover = Arc::new(|| vec![Agent::Claude, Agent::Codex]);
        service.runner = Arc::new(move |agent, mode| {
            ran_bg.lock().unwrap().push((agent, mode));
            Ok(UpdateOutcome::UpToDate {
                agent,
                version: Some("1.0.0".into()),
                method: UpdateMethod::SelfUpdate {
                    program: "/usr/local/bin/agent".into(),
                    args: vec!["update".into()],
                },
            })
        });
        cx.set_global(service);

        // Both Claude and Codex are initially idle when the auto pass starts.
        assert!(
            CliUpdater::poll_from_window(window_id, true, HashSet::new(), started, cx)
                .1
                .is_empty()
        );
        assert!(CliUpdater::is_running(cx));

        // While Claude is updating, Codex starts working and reports busy before
        // the sequential batch reaches Codex.
        cx.spawn(async move |cx| {
            for _ in 0..32 {
                let claude_updating = cx.update(|cx| {
                    CliUpdater::entry(Agent::Claude, cx)
                        .is_some_and(|e| matches!(e.stage, CliUpdateStage::Updating { .. }))
                });
                if claude_updating {
                    cx.update(|cx| {
                        let _ = CliUpdater::poll_from_window(
                            window_id,
                            true,
                            HashSet::from([Agent::Codex]),
                            Instant::now(),
                            cx,
                        );
                    });
                    break;
                }
                cx.background_executor().spawn(async {}).await;
            }
        })
        .detach();
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        // Codex became busy before its turn, so only Claude ran.
        assert_eq!(
            *ran.lock().unwrap(),
            vec![(Agent::Claude, UpdateMode::Background)]
        );
    });
}

#[gpui::test]
fn auto_pass_stops_remaining_agents_when_disabled_mid_pass(cx: &mut gpui::TestAppContext) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let ran_bg = Arc::clone(&ran);
    let started = Instant::now();

    cx.update(|cx| {
        let window_id = test_window_id(cx);
        let mut service = CliUpdater::new(true, started - STARTUP_DELAY);
        service.discover = Arc::new(|| vec![Agent::Claude, Agent::Codex]);
        service.runner = Arc::new(move |agent, mode| {
            ran_bg.lock().unwrap().push((agent, mode));
            Ok(UpdateOutcome::UpToDate {
                agent,
                version: Some("1.0.0".into()),
                method: UpdateMethod::SelfUpdate {
                    program: "/usr/local/bin/agent".into(),
                    args: vec!["update".into()],
                },
            })
        });
        cx.set_global(service);

        assert!(
            CliUpdater::poll_from_window(window_id, true, HashSet::new(), started, cx)
                .1
                .is_empty()
        );
        assert!(CliUpdater::is_running(cx));

        // Disable `auto_update_clis` while Claude is updating; Codex must not start.
        cx.spawn(async move |cx| {
            for _ in 0..32 {
                let claude_updating = cx.update(|cx| {
                    CliUpdater::entry(Agent::Claude, cx)
                        .is_some_and(|e| matches!(e.stage, CliUpdateStage::Updating { .. }))
                });
                if claude_updating {
                    cx.update(|cx| {
                        let _ = CliUpdater::poll_from_window(
                            window_id,
                            false,
                            HashSet::new(),
                            Instant::now(),
                            cx,
                        );
                    });
                    break;
                }
                cx.background_executor().spawn(async {}).await;
            }
        })
        .detach();
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        assert_eq!(
            *ran.lock().unwrap(),
            vec![(Agent::Claude, UpdateMode::Background)]
        );
    });
}

#[test]
fn maps_herdr_agent_identities_and_acp_display_names() {
    assert_eq!(agent_from_identity("claude"), Some(Agent::Claude));
    assert_eq!(agent_from_identity("claude-code"), Some(Agent::Claude));
    assert_eq!(agent_from_identity("Claude Code"), Some(Agent::Claude));
    assert_eq!(agent_from_identity("codex"), Some(Agent::Codex));
    assert_eq!(agent_from_identity("agy"), Some(Agent::Antigravity));
    assert_eq!(
        agent_from_identity("antigravity_cli"),
        Some(Agent::Antigravity)
    );
    assert_eq!(agent_from_identity("opencode"), Some(Agent::Opencode));
    assert_eq!(agent_from_identity("Kimi Code"), Some(Agent::Kimi));
    assert_eq!(agent_from_identity("Muse Code"), Some(Agent::Muse));
    assert_eq!(agent_from_identity("pi"), Some(Agent::Pi));
    assert_eq!(agent_from_identity("unknown-tool"), None);

    // ACP chats report `agent = "acp"` and `display_agent = "<CLI display name>"`.
    assert_eq!(
        resolve_busy_agent(Some("acp"), Some("Codex")),
        Some(Agent::Codex)
    );
    assert_eq!(
        resolve_busy_agent(Some("acp"), Some("Antigravity")),
        Some(Agent::Antigravity)
    );
    assert_eq!(
        resolve_busy_agent(Some("acp"), Some("Kimi Code")),
        Some(Agent::Kimi)
    );
    assert_eq!(resolve_busy_agent(Some("acp"), None), None);
}
