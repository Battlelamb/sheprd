//! A new worktree that opens as a chat: the line run in its root pane,
//! which carries the program and `[chat.env]` itself, and the ways it is
//! refused.

use crate::{
    chat::start::{self, AgentChoice, shell_line},
    sidebar::layout_tests::fixture_window,
    window::MockPeer,
    worktree_landing::{Landing, Launch, Picker},
};
use sheprd_chat_protocol::Agent;
use std::{collections::BTreeMap, path::Path};

#[test]
fn the_line_carries_the_program_its_choice_and_environment() {
    let program = Path::new("/Applications/Sheprd.app/Contents/MacOS/herdr-acp");
    assert_eq!(
        shell_line(
            Agent::Claude,
            program,
            AgentChoice::Fixed,
            &BTreeMap::new(),
            None
        )
        .unwrap(),
        " sh -c 'exec \"$0\" \"$@\"' '/Applications/Sheprd.app/Contents/MacOS/herdr-acp' 'claude'"
    );
    let env = BTreeMap::from([("ANTHROPIC_MODEL".to_owned(), "opus".to_owned())]);
    assert_eq!(
        shell_line(Agent::Codex, program, AgentChoice::Open, &env, None).unwrap(),
        " sh -c 'exec \"$0\" \"$@\"' 'env' 'ANTHROPIC_MODEL=opus' \
         '/Applications/Sheprd.app/Contents/MacOS/herdr-acp' '--choose' 'codex'"
    );
    assert_eq!(
        shell_line(
            Agent::Antigravity,
            program,
            AgentChoice::Open,
            &BTreeMap::new(),
            None
        )
        .unwrap(),
        " sh -c 'exec \"$0\" \"$@\"' '/Applications/Sheprd.app/Contents/MacOS/herdr-acp' '--choose' 'antigravity'"
    );
    // A quote would end the word early, so no line is typed.
    let env = BTreeMap::from([("NOTE".to_owned(), "it's".to_owned())]);
    assert!(shell_line(Agent::Claude, program, AgentChoice::Fixed, &env, None).is_none());
}

#[gpui::test]
fn a_chat_line_needs_chats_on_and_the_program(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&[]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            assert!(view.chat_line(Agent::Claude).is_ok());
            view.chats.program = crate::chat::Program::Looking;
            assert!(view.may_start_chat());
            assert!(matches!(
                view.chat_line(Agent::Claude),
                Err(start::Error::ProgramUnknown)
            ));
            view.chats.program = crate::chat::Program::Missing;
            assert!(!view.may_start_chat());
            view.config.features.acp_chats = false;
            assert!(matches!(
                view.chat_line(Agent::Claude),
                Err(start::Error::Disabled)
            ));
        })
    });
}

/// The created checkout's root pane gets the chat's line through Herdr's
/// API, one argument whole, as Teleport runs a line in a Herdr 1 pane.
#[test]
fn a_created_worktree_runs_its_chat_through_herdr() {
    let line = shell_line(
        Agent::Claude,
        Path::new("/opt/herdr-acp"),
        AgentChoice::Fixed,
        &BTreeMap::new(),
        None,
    )
    .unwrap();
    assert_eq!(
        crate::worktree_landing::chat_run_args("w6:p1", &line),
        ["pane", "run", "w6:p1", line.as_str()]
    );
}

/// A created worktree whose chat cannot start yet says so, and still
/// remembers the choice for the next dialog.
#[gpui::test]
fn a_created_worktree_reports_a_chat_it_cannot_start(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&[]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            // Refused before any host run, so the test never reaches a daemon.
            view.chats.program = crate::chat::Program::Looking;
            let host = crate::teleport::host_for(&sheprd_client::ConnectTarget::Local).unwrap();
            let picker = Picker::new(host, Landing::Chat(Agent::Claude), true);
            let launch = Launch::new(&picker);
            let created = serde_json::json!({"result":{"type":"worktree_created",
                "workspace":{"workspace_id":"w6"},"root_pane":{"pane_id":"w6:p1"}}});
            view.land(launch, &created, cx);
            assert!(view.local_error.is_some());
        });
        assert_eq!(
            crate::worktree_landing::Remembered::landing(cx),
            Landing::Chat(Agent::Claude)
        );
    });
}

/// The search for the program ends while the dialog is open: a chat it
/// can no longer start is not left chosen.
#[gpui::test]
fn the_open_dialog_follows_the_program_search(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&[]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            view.chats.program = crate::chat::Program::Looking;
            let host = crate::teleport::host_for(&sheprd_client::ConnectTarget::Local).unwrap();
            let mut picker = Picker::new(host, Landing::Chat(Agent::Codex), view.may_start_chat());
            picker.offer(Ok(vec![crate::teleport::AgentKind::Codex]));
            view.menu.landing = Some(picker);
            view.chats.program = crate::chat::Program::Missing;
            view.refresh_landing_chats();
            let picker = view.menu.landing.as_ref().unwrap();
            assert_eq!(
                picker.chosen,
                Landing::Agent(crate::teleport::AgentKind::Codex)
            );
            assert!(picker.offered_chats().is_empty());
        })
    });
}

fn brief(copy: Option<&str>) -> crate::chat::brief::Brief {
    crate::chat::brief::Brief {
        file: "/tmp/sheprd-brief-1.md".into(),
        from: None,
        endpoint: sheprd_chat_protocol::EndpointId::random(),
        parent: None,
        copy: copy.map(|path| crate::chat::brief::Copy {
            target: sheprd_client::ConnectTarget::Local,
            path: path.into(),
        }),
        find: false,
        no_push: false,
    }
}

/// A new worktree's chat asked a prompt names its brief before the agent,
/// as `sheprd chat new --prompt` starts one.
#[test]
fn the_line_names_the_brief_before_the_agent() {
    let line = shell_line(
        Agent::Claude,
        Path::new("/opt/herdr-acp"),
        AgentChoice::Fixed,
        &BTreeMap::new(),
        Some(&brief(None)),
    )
    .unwrap();
    assert!(
        line.ends_with("'/opt/herdr-acp' '--brief-file' '/tmp/sheprd-brief-1.md' 'claude'"),
        "{line}"
    );
}

/// On another host the line reads the brief's copy there from the variable
/// it sets itself: a typed line has no environment of its own.
#[test]
fn a_remote_line_sets_the_brief_copy_it_reads() {
    let brief = brief(Some("/home/me/.cache/sheprd-brief-1.md"));
    let line = start::remote_command_line(
        Agent::Claude,
        Some(&brief),
        crate::config::chat::PiProgram::default(),
    );
    let line = start::with_brief_file(&line, &brief);
    let set = line.strip_prefix(" env SHEPRD_BRIEF_FILE=").unwrap();
    assert!(set.contains("/home/me/.cache/sheprd-brief-1.md"), "{line}");
    assert!(line.contains("--brief-file"), "{line}");
}
