use super::*;
use sheprd_client::agent_manage::{Error, update::UpdateMethod};
use std::sync::Mutex;

#[gpui::test]
fn update_agent_sets_updating_synchronously_and_records_outcome(cx: &mut gpui::TestAppContext) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);

    cx.update(|cx| {
        let mut service = CliUpdater::new(true, Instant::now());
        service.runner = Arc::new(move |agent| {
            recorded.lock().unwrap().push(agent);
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
        assert!(entry.stage.is_updating());
        // Double submission while pending is prevented.
        assert!(!CliUpdater::update_agent(Agent::Claude, cx));
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        assert_eq!(*calls.lock().unwrap(), vec![Agent::Codex]);
        let entry = CliUpdater::entry(Agent::Codex, cx).unwrap();
        assert_eq!(
            entry.stage,
            CliUpdateStage::Updated {
                previous: Some("0.174.0".into()),
                current: Some("0.178.0".into()),
                method: "mise".into(),
            }
        );
        let notices = CliUpdater::poll_from_window(true, HashSet::new(), Instant::now(), cx);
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
fn failure_clears_running_and_preserves_error_in_place(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        let mut service = CliUpdater::new(false, Instant::now());
        service.runner = Arc::new(|_| Err(Error::UpdateFailed("network unreachable".into())));
        cx.set_global(service);
        assert!(CliUpdater::update_agent(Agent::Claude, cx));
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
    });
}

#[gpui::test]
fn auto_pass_waits_for_startup_delay_and_skips_busy_agents(cx: &mut gpui::TestAppContext) {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let ran_bg = Arc::clone(&ran);
    let started = Instant::now();

    cx.update(|cx| {
        let mut service = CliUpdater::new(true, started);
        service.discover = Arc::new(|| vec![Agent::Claude, Agent::Codex, Agent::Antigravity]);
        service.runner = Arc::new(move |agent| {
            ran_bg.lock().unwrap().push(agent);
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
        assert!(CliUpdater::poll_from_window(true, busy.clone(), started, cx).is_empty());
        assert!(!CliUpdater::is_running(cx));

        // When disabled, nothing runs even past STARTUP_DELAY.
        assert!(
            CliUpdater::poll_from_window(false, busy.clone(), started + STARTUP_DELAY, cx)
                .is_empty()
        );
        assert!(!CliUpdater::is_running(cx));

        // Enabled and past STARTUP_DELAY starts pass and skips busy Claude.
        assert!(CliUpdater::poll_from_window(true, busy, started + STARTUP_DELAY, cx).is_empty());
        assert!(CliUpdater::is_running(cx));
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert!(!CliUpdater::is_running(cx));
        assert_eq!(*ran.lock().unwrap(), vec![Agent::Codex, Agent::Antigravity]);
    });
}

#[test]
fn maps_herdr_agent_identities() {
    assert_eq!(agent_from_identity("claude"), Some(Agent::Claude));
    assert_eq!(agent_from_identity("claude-code"), Some(Agent::Claude));
    assert_eq!(agent_from_identity("codex"), Some(Agent::Codex));
    assert_eq!(agent_from_identity("agy"), Some(Agent::Antigravity));
    assert_eq!(
        agent_from_identity("antigravity_cli"),
        Some(Agent::Antigravity)
    );
    assert_eq!(agent_from_identity("opencode"), Some(Agent::Opencode));
    assert_eq!(agent_from_identity("pi"), Some(Agent::Pi));
    assert_eq!(agent_from_identity("unknown-tool"), None);
}
