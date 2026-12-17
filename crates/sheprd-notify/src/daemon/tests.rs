use super::*;
use serde_json::json;
use sheprd_backend::{AgentStatus, RunState};
use sheprd_session::saved::SavedTabs;

const DELAY: Duration = Duration::from_secs(1);

fn tabs() -> SavedTabs {
    SavedTabs::parse(
        &serde_json::to_vec(&json!({
            "tabs": [
                {"id": 1, "scope": "s", "workspace_id": "w", "title": "build",
                 "location": {"kind": "core_terminal", "panes": "t1"}},
                {"id": 2, "scope": "s", "workspace_id": "w", "title": "docs",
                 "location": {"kind": "core_terminal", "panes": "t2"}}
            ],
            "workspaces": [
                {"id": "w", "scope": "s", "label": "api", "cwd": "/code/api", "custom": true}
            ]
        }))
        .unwrap(),
    )
    .unwrap()
}

fn info(id: &str, agent: AgentStatus) -> TerminalInfo {
    TerminalInfo {
        agent,
        cwd: None,
        foreground: None,
        id: TerminalId::new(id).unwrap(),
        labels: Default::default(),
        name: None,
        reporter: None,
        state: RunState::Running,
        title: Some("Fix login".into()),
    }
}

/// Runs two rounds: every terminal working, then as `now`, and returns
/// what posts once the delay is over.
fn changes(mutes: &str, now: &[(&str, AgentStatus)]) -> Vec<(String, News)> {
    let tabs = tabs();
    let mutes = Mutes::parse(mutes.as_bytes());
    let view = View {
        scope: Some("s"),
        tabs: Some(&tabs),
        mutes: &mutes,
    };
    let mut heard = Heard::default();
    let start = Instant::now();
    let working: Vec<TerminalInfo> = now
        .iter()
        .map(|(id, _)| info(id, AgentStatus::Working))
        .collect();
    assert!(step(&mut heard, &view, &working, start, start, DELAY).is_empty());
    let changed: Vec<TerminalInfo> = now.iter().map(|(id, status)| info(id, *status)).collect();
    let later = start + Duration::from_millis(10);
    assert!(
        step(&mut heard, &view, &changed, later, later, DELAY).is_empty(),
        "waits out the delay"
    );
    let due = later + DELAY;
    step(&mut heard, &view, &changed, due, due, DELAY)
        .into_iter()
        .map(|(terminal, news)| (terminal.as_str().to_owned(), news))
        .collect()
}

#[test]
fn an_agent_the_app_shows_posts_once_its_change_held() {
    assert_eq!(
        changes(
            "{}",
            &[("t1", AgentStatus::Blocked), ("t2", AgentStatus::Done)]
        ),
        [
            ("t1".to_owned(), News::NeedsYou),
            ("t2".to_owned(), News::Finished)
        ]
    );
}

#[test]
fn an_agent_in_no_tab_of_the_app_is_not_told() {
    assert!(changes("{}", &[("t9", AgentStatus::Blocked)]).is_empty());
}

#[test]
fn a_muted_tab_or_device_keeps_its_agents_quiet() {
    let tab = r#"{"kept":[{"scope":"s","kind":"tab","id":"1","muted_at":1}]}"#;
    assert_eq!(
        changes(
            tab,
            &[("t1", AgentStatus::Blocked), ("t2", AgentStatus::Blocked)]
        ),
        [("t2".to_owned(), News::NeedsYou)]
    );
    assert!(changes(r#"{"hosts":["local"]}"#, &[("t1", AgentStatus::Blocked)]).is_empty());
}

#[test]
fn daemon_snapshot_projects_terminals_and_chats_for_notifications() {
    use sheprd_daemon::{
        boot::BootId,
        protocol::{
            Agent, BootPolicy, ChatRecord, EndpointId, RunState as DaemonRunState, Spaces,
            StateSnapshot, TerminalRecord, ThreadId,
        },
    };
    let thread_id = ThreadId::random();
    let snapshot = StateSnapshot {
        seq: 1,
        boot_id: BootId::new("boot-notify").unwrap(),
        spaces_version: 0,
        spaces: Spaces::default(),
        terminals: vec![TerminalRecord {
            id: TerminalId::new("sheprd-t1").unwrap(),
            workspace_id: None,
            label: Some("build".to_owned()),
            labels: Default::default(),
            cwd: "/code/api".to_owned(),
            argv: Vec::new(),
            env: Vec::new(),
            cols: 80,
            rows: 24,
            title: Some("cargo test".to_owned()),
            foreground: None,
            reporter: None,
            osc7577: None,
            boot_policy: BootPolicy::Shell,
            run_state: DaemonRunState::Blocked,
            last_boot_id: None,
            holder_pid: Some(12),
            exit_code: None,
            updated_at: 0,
            closed: false,
        }],
        chats: vec![ChatRecord {
            thread_id,
            endpoint_id: EndpointId::random(),
            workspace_id: None,
            cwd: "/code/api".to_owned(),
            agent: Agent::Claude,
            adapter: 0,
            session_id: None,
            title: Some("Review PR".to_owned()),
            run_state: DaemonRunState::Working,
            blocked_reason: None,
            last_tool: None,
            auto_continue: true,
            auto_resume_turn_id: None,
            auto_resume_count: 0,
            queued_prompts: Vec::new(),
            last_boot_id: None,
            worker_pid: Some(34),
            archived: false,
            updated_at: 0,
        }],
    };
    let infos = daemon_infos(&snapshot);
    assert_eq!(infos.len(), 2);
    assert_eq!(infos[0].id.as_str(), "sheprd-t1");
    assert_eq!(infos[0].agent, AgentStatus::Blocked);
    assert_eq!(infos[1].id.as_str(), format!("sheprd-chat-{thread_id}"));
    assert_eq!(infos[1].agent, AgentStatus::Working);
    assert_eq!(infos[1].reporter.as_deref(), Some("claude"));
}

#[test]
fn a_notification_reads_as_the_apps() {
    let tabs = tabs();
    let mutes = Mutes::default();
    let view = View {
        scope: Some("s"),
        tabs: Some(&tabs),
        mutes: &mutes,
    };
    let messages = Messages::english();
    let terminal = TerminalId::new("t1").unwrap();
    let posted = describe(&terminal, None, &view, &messages, News::NeedsYou, None);
    assert_eq!(posted.tag, "herdr-core:t1");
    assert_eq!(
        posted.title, "Agent needs you",
        "an agent that reports no name"
    );
    assert_eq!(posted.body, "api · build");
    let info = info("t1", AgentStatus::Done);
    let posted = describe(
        &terminal,
        Some(&info),
        &view,
        &messages,
        News::Finished,
        None,
    );
    // A finished turn leads with its task, and says who finished it where.
    assert_eq!(posted.title, "Fix login");
    assert_eq!(posted.body, "Agent finished · api · build");
}

#[test]
fn a_removed_app_takes_its_service_along_but_an_update_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("sheprd");
    let start = Instant::now();
    let minutes = |n: u64| start + Duration::from_secs(60 * n);
    let mut gone = Gone::default();
    std::fs::write(&app, b"").unwrap();
    assert!(!gone.removed(&app, start));
    // An update replaces it within seconds.
    std::fs::remove_file(&app).unwrap();
    assert!(!gone.removed(&app, minutes(1)));
    std::fs::write(&app, b"").unwrap();
    assert!(!gone.removed(&app, minutes(2)));
    // Removed for good.
    std::fs::remove_file(&app).unwrap();
    assert!(!gone.removed(&app, minutes(3)));
    assert!(!gone.removed(&app, minutes(12)));
    assert!(gone.removed(&app, minutes(13)));
}
