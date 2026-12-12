//! `/resume` in the composer: the picker lists this computer's earlier
//! sessions of the chat's project, and a session a chat already runs is
//! shown rather than started again.

use super::{
    overlay::{attach_with, open, poll},
    *,
};
use crate::{
    SheprdWindow,
    traces::service::{Service, Snapshot},
};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use sheprd_chat_protocol::SessionInfo;
use sheprd_client::{ConnectTarget, herdr::AgentKind};
use sheprd_traces::{Host, Store, redact::Redactor};
use std::path::Path;

/// One Claude Code session log of `session` in `cwd`, under `logs`,
/// written `minutes` ago.
fn log(logs: &Path, (session, minutes): (&str, i64), cwd: &str, prompt: &str) {
    let at = chrono::Utc::now() - chrono::Duration::minutes(minutes);
    let line = serde_json::json!({
        "type": "user",
        "timestamp": at.to_rfc3339(),
        "sessionId": session,
        "cwd": cwd,
        "message": {"content": prompt},
    });
    std::fs::write(logs.join(format!("{session}.jsonl")), format!("{line}\n")).unwrap();
}

/// The app's index of this computer's sessions, at `dir`: this chat's,
/// an earlier one under its folder, and one of another project.
fn index(dir: &Path, folder: &str, cx: &mut TestAppContext) {
    let logs = dir.join("logs");
    std::fs::create_dir(&logs).unwrap();
    log(&logs, ("current", 1), folder, "This chat");
    log(
        &logs,
        ("earlier", 30),
        &format!("{folder}/crates"),
        "An earlier fix",
    );
    log(
        &logs,
        ("elsewhere", 5),
        "/somewhere/else",
        "Another project",
    );
    let path = dir.join("private/traces.sqlite3");
    let host = Host {
        id: Host::id_of("fixture"),
        label: "fixture".into(),
        user: "me@fixture".into(),
        os: "test".into(),
    };
    let roots = [sheprd_traces::Root {
        agent: AgentKind::Claude,
        dir: logs,
    }];
    let mut store = Store::open(&path).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    sheprd_traces::index(&mut store, &host, &roots, &Redactor::new(None), now).unwrap();
    let (service, _) = Service::fixture(path, Snapshot::default());
    cx.update(|cx| cx.set_global(service));
}

/// A chat running session `current` in `folder`.
fn in_folder(folder: &str) -> ServerMessage {
    let mut transcript = Transcript::new("Claude");
    transcript.status = Status::Idle;
    transcript.entries = vec![agent(1, "Ready.")];
    transcript.session = Some(SessionInfo {
        can_steer: false,
        continued: None,
        cwd: Some(folder.into()),
        id: "current".into(),
        title: None,
    });
    ServerMessage::Snapshot {
        cursor: cursor(1, 0),
        transcript: Box::new(transcript),
    }
}

/// The program found, once the window's own search for it has ended, so
/// that search cannot replace the one held here.
fn found_program(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    view.update(cx, |view, _| {
        view.chats.program = crate::chat::Program::Found(PathBuf::from("/opt/herdr-acp"));
    });
}

fn composer_text(view: &Entity<SheprdWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |view, cx| {
        let pane = view.chats.pane("w1:p1").unwrap();
        pane.composer.as_ref().unwrap().read(cx).text().to_owned()
    })
}

fn settle(view: &Entity<SheprdWindow>, program: &Program, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    poll(view, program, cx);
}

#[gpui::test]
fn resume_lists_this_projects_sessions_and_shows_the_open_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let folder = project.path().to_str().unwrap().to_owned();
    index(dir.path(), &folder, cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, in_folder(&folder), cx);
    found_program(&view, cx);
    cx.simulate_input("/res");
    poll(&view, &program, cx);
    assert!(cx.debug_bounds("chat-resume-completion").is_some());
    cx.simulate_input("ume");
    cx.simulate_keystrokes("enter");
    settle(&view, &program, cx);
    // The command opened the picker rather than reaching the agent.
    assert!(cx.debug_bounds("chat-resume-popover").is_some());
    assert_eq!(composer_text(&view, cx), "");
    assert!(cx.debug_bounds("chat-resume-row-0").is_some());
    assert!(cx.debug_bounds("chat-resume-row-1").is_some());
    assert!(cx.debug_bounds("chat-resume-row-2").is_none());
    // The search narrows the list.
    cx.simulate_input("earlier");
    settle(&view, &program, cx);
    assert!(cx.debug_bounds("chat-resume-row-0").is_some());
    assert!(cx.debug_bounds("chat-resume-row-1").is_none());
    cx.simulate_keystrokes("escape");
    settle(&view, &program, cx);
    assert!(cx.debug_bounds("chat-resume-popover").is_none());
    // Picking the session this chat runs closes the picker, starting none.
    cx.simulate_input("/resume");
    cx.simulate_keystrokes("enter");
    settle(&view, &program, cx);
    let row = cx.debug_bounds("chat-resume-row-0").unwrap();
    cx.simulate_click(row.center(), Modifiers::default());
    settle(&view, &program, cx);
    assert!(cx.debug_bounds("chat-resume-popover").is_none());
    view.read_with(cx, |view, _| {
        assert!(!view.chat_starting());
        assert_eq!(view.chat_running("current").as_deref(), Some("w1:p1"));
        assert!(view.chat_running("earlier").is_none());
    });
}

#[gpui::test]
fn the_long_form_editor_keeps_enter_after_resume_for_a_new_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let folder = project.path().to_str().unwrap().to_owned();
    index(dir.path(), &folder, cx);
    let (view, _peer, cx) = open(cx, ConnectTarget::Local);
    let program = Program::new();
    let _stream = attach_with(&view, &program, in_folder(&folder), cx);
    found_program(&view, cx);
    let expand = cx.debug_bounds("chat-long-form").unwrap();
    cx.simulate_click(expand.center(), Modifiers::default());
    settle(&view, &program, cx);
    cx.simulate_input("/resume");
    poll(&view, &program, cx);
    // The completion still shows, but Enter writes a new line.
    assert!(cx.debug_bounds("chat-resume-completion").is_some());
    cx.simulate_keystrokes("enter");
    settle(&view, &program, cx);
    assert!(cx.debug_bounds("chat-resume-popover").is_none());
    assert_eq!(composer_text(&view, cx), "/resume\n");
}
