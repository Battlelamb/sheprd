use super::*;
use crate::traces::service;
use sheprd_client::{device_tags::ComputerTags, herdr::AgentKind};
use sheprd_control_protocol::ActivityPanel;
use sheprd_traces::{Host, Root, Store, redact::Redactor};

const NOW: i64 = 1_800_000_000_000;

fn setup_traces_fixture(
    cx: &mut gpui::TestAppContext,
) -> (
    tempfile::TempDir,
    Host,
    Host,
    String,
    String,
    service::Snapshot,
    impl Fn(service::Snapshot) + use<>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private/traces.sqlite3");
    let work_logs = dir.path().join("work-sessions");
    let personal_logs = dir.path().join("personal-sessions");
    std::fs::create_dir_all(&work_logs).unwrap();
    std::fs::create_dir_all(&personal_logs).unwrap();

    let work_lines = format!(
        "{}\n{}\n",
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-01T10:00:00Z",
            "cwd": "/code/work-app",
            "gitBranch": "feat/billing",
            "message": { "content": "debug billing token expiry" }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-12-01T10:01:00Z",
            "message": { "content": [{ "type": "text", "text": "found zephyr_billing_token mismatch" }] }
        })
    );
    let personal_lines = format!(
        "{}\n{}\n",
        serde_json::json!({
            "type": "user",
            "timestamp": "2026-12-01T10:00:00Z",
            "cwd": "/code/home-app",
            "gitBranch": "main",
            "message": { "content": "tune audio synth patch" }
        }),
        serde_json::json!({
            "type": "assistant",
            "timestamp": "2026-12-01T10:01:00Z",
            "message": { "content": [{ "type": "text", "text": "adjusted zephyr_home_synth filter" }] }
        })
    );
    std::fs::write(work_logs.join("work-s1.jsonl"), work_lines).unwrap();
    std::fs::write(personal_logs.join("home-s1.jsonl"), personal_lines).unwrap();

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
    let (svc, publish) = service::Service::fixture(path, snapshot.clone());
    cx.update(|cx| cx.set_global(svc));
    (
        dir,
        work_host,
        personal_host,
        work_session_id,
        personal_session_id,
        snapshot,
        publish,
    )
}

#[gpui::test]
fn sidebar_search_finds_live_sessions_and_synced_traces_following_tag_tabs(
    cx: &mut gpui::TestAppContext,
) {
    let (
        _dir,
        _work_host,
        _personal_host,
        work_session_id,
        _personal_session_id,
        snapshot,
        publish,
    ) = setup_traces_fixture(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut view = connected(window, cx);
        // Keep the activity bar off to verify opening a trace hit still makes
        // the Traces panel visible instead of silently doing nothing.
        view.config.sidebar_style.activity_bar = false;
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
    // traces, starts pending synchronously, and ignores Enter while loading so
    // it does not clear the query or start a finder agent.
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
    cx.simulate_keystrokes("enter");
    assert_eq!(
        view.read_with(cx, |view, _| view.sidebar_search.query().map(str::to_owned)),
        Some("zephyr".to_owned()),
        "Enter while loading must not clear the query or ask an agent"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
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

    // 2b. A background snapshot update while the same query is open must keep
    // completed transcript hits visible instead of clearing them during refresh.
    publish(snapshot);
    view.update(cx, |view, cx| view.poll_traces(cx));
    let during_refresh = view.read_with(cx, |view, cx| view.sidebar_search_hits(cx));
    assert_eq!(
        during_refresh.len(),
        2,
        "refreshing the same query should keep existing trace hits visible"
    );
    cx.run_until_parked();

    // 3. Narrowing to the `work` tag tab filters trace hits to `work` hosts only.
    view.update(cx, |view, cx| {
        view.device_tag_filter = Some("work".into());
        view.refresh_sidebar_trace_search(cx);
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(100));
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

    // 4. Pressing Enter opens the Traces panel (enabling the activity bar if it
    // was off) with that session selected and loads its events, even if the
    // session is outside the default 30-day range.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        full_draw(window, cx).clear(cx);
        let view = view.read(cx);
        assert!(view.activity_bar_shown());
        assert_eq!(view.activity_section(), Some(ActivityPanel::Traces));
        let page = view.traces.page.as_ref().unwrap();
        assert_eq!(page.selected.as_deref(), Some(work_session_id.as_str()));
        assert!(matches!(page.detail, Some(crate::traces::Detail::Loaded(ref e)) if !e.is_empty()));
        assert!(view.sidebar_search.query().is_none());
    });
    assert!(cx.debug_bounds("traces-detail").is_some());
}
