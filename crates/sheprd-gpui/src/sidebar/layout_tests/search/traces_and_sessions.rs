use super::*;
use crate::traces::service;
use sheprd_client::{device_tags::ComputerTags, herdr::AgentKind};
use sheprd_control_protocol::ActivityPanel;
use sheprd_traces::{Host, Root, Store, redact::Redactor};

const NOW: i64 = 1_800_000_000_000;

fn setup_traces_fixture(
    cx: &mut gpui::TestAppContext,
) -> (tempfile::TempDir, Host, Host, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/traces.sqlite3");
    let work_logs = dir.path().join("work-sessions");
    let personal_logs = dir.path().join("personal-sessions");
    std::fs::create_dir_all(&work_logs).unwrap();
    std::fs::create_dir_all(&personal_logs).unwrap();

    let work_line = format!(
        "{}\n",
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-01T10:00:00Z",
            "cwd": "/code/work-app",
            "gitBranch": "feat/billing",
            "message": { "content": "debug zephyr_billing_token expiry" }
        })
    );
    let personal_line = format!(
        "{}\n",
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-01T10:00:00Z",
            "cwd": "/code/home-app",
            "gitBranch": "main",
            "message": { "content": "tune zephyr_home_synth audio patch" }
        })
    );
    std::fs::write(work_logs.join("work-s1.jsonl"), work_line).unwrap();
    std::fs::write(personal_logs.join("home-s1.jsonl"), personal_line).unwrap();

    let work_host = Host {
        id: Host::id_of("work-box"),
        label: "work-box".into(),
        user: "me@work-box".into(),
        os: "linux".into(),
    };
    let personal_host = Host {
        id: Host::id_of("home-box"),
        label: "home-box".into(),
        user: "me@home-box".into(),
        os: "linux".into(),
    };

    let mut store = Store::open(&path).unwrap();
    sheprd_traces::index(
        &mut store,
        &work_host,
        &[Root {
            agent: AgentKind::Claude,
            dir: work_logs,
        }],
        &Redactor::new(None),
        NOW,
    )
    .unwrap();
    sheprd_traces::index(
        &mut store,
        &personal_host,
        &[Root {
            agent: AgentKind::Claude,
            dir: personal_logs,
        }],
        &Redactor::new(None),
        NOW,
    )
    .unwrap();
    store
        .set_host_tags(
            &work_host.id,
            ComputerTags {
                tags: vec!["work".into()],
                updated_ms: 10,
            },
            10,
        )
        .unwrap();
    store
        .set_host_tags(
            &personal_host.id,
            ComputerTags {
                tags: vec!["personal".into()],
                updated_ms: 10,
            },
            10,
        )
        .unwrap();

    let sessions = store.sessions(None, 10).unwrap();
    let work_session_id = sessions
        .iter()
        .find(|s| s.host_id == work_host.id)
        .unwrap()
        .id
        .clone();
    let personal_session_id = sessions
        .iter()
        .find(|s| s.host_id == personal_host.id)
        .unwrap()
        .id
        .clone();

    let snapshot = service::snapshot(&store).unwrap();
    let (svc, _) = service::Service::fixture(path, snapshot);
    cx.update(|cx| cx.set_global(svc));
    (
        dir,
        work_host,
        personal_host,
        work_session_id,
        personal_session_id,
    )
}

#[gpui::test]
fn sidebar_search_finds_live_sessions_and_synced_traces_following_tag_tabs(
    cx: &mut gpui::TestAppContext,
) {
    let (_dir, _work_host, _personal_host, work_session_id, _personal_session_id) =
        setup_traces_fixture(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = connected(window, cx);
        view.config.sidebar_style.activity_bar = true;
        view.poll_traces(cx);
        view
    });
    cx.simulate_resize(size(px(800.), px(700.)));
    cx.run_until_parked();

    // 1. Live agent session from the connected snapshot is matched immediately.
    type_query(&view, "Investigate sidebar", cx);
    let hits = view.read_with(cx, |view, cx| view.sidebar_search_hits(cx));
    assert!(
        hits.iter()
            .any(|hit| matches!(hit.target, crate::sidebar::search::Target::Session { .. })),
        "expected live session hit, got {hits:?}"
    );
    // Clear before the next query.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // 2. Full-text FTS5 trace search across all hosts finds both work & personal
    // traces, and starts pending synchronously before the background read finishes.
    cx.update(|window, cx| {
        let focus = view.read(cx).sidebar_search.input.read(cx).focus.clone();
        window.focus(&focus, cx);
        full_draw(window, cx).clear(cx);
    });
    cx.simulate_input("zephyr");
    assert!(
        view.read_with(cx, |view, _| view.sidebar_search.traces.is_loading()),
        "trace search should enter pending state synchronously on input"
    );
    cx.run_until_parked();
    cx.update(|window, cx| full_draw(window, cx).clear(cx));

    let all_hits = view.read_with(cx, |view, cx| view.sidebar_search_hits(cx));
    let trace_ids: Vec<&str> = all_hits
        .iter()
        .filter_map(|hit| match &hit.target {
            crate::sidebar::search::Target::Trace(session) => Some(session.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        trace_ids.len(),
        2,
        "expected both hosts' traces: {all_hits:?}"
    );

    // 3. Narrowing to the `work` tag tab filters trace hits to `work` hosts only.
    view.update(cx, |view, cx| {
        view.device_tag_filter = Some("work".into());
        view.refresh_sidebar_trace_search(cx);
    });
    cx.run_until_parked();
    let work_hits = view.read_with(cx, |view, cx| view.sidebar_search_hits(cx));
    let work_trace_ids: Vec<&str> = work_hits
        .iter()
        .filter_map(|hit| match &hit.target {
            crate::sidebar::search::Target::Trace(session) => Some(session.id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(work_trace_ids, [work_session_id.as_str()]);

    // 4. Pressing Enter opens the Traces panel with that session selected and
    // loads its events, even if the session is outside the default 30-day range.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        full_draw(window, cx).clear(cx);
        let view = view.read(cx);
        assert_eq!(view.activity_section(), Some(ActivityPanel::Traces));
        let page = view.traces.page.as_ref().expect("traces page opened");
        assert_eq!(page.selected.as_deref(), Some(work_session_id.as_str()));
        assert!(matches!(page.detail, Some(crate::traces::Detail::Loaded(ref e)) if !e.is_empty()));
        assert!(view.sidebar_search.query().is_none());
    });
    assert!(cx.debug_bounds("traces-detail").is_some());
}
