//! A chat started with a brief (`sheprd chat new --prompt`): the program
//! is told its file through the tab's environment, and a chat on another
//! host reads a copy made there first.

use super::*;
use crate::{
    chat::{
        brief::{Brief, FILE_ENV},
        start::{self, AgentChoice, command_line},
    },
    sidebar::layout_tests::fixture_window,
    window::MockPeer,
};
use serde_json::json;
use sheprd_chat_protocol::{Agent, PiProgram};

fn brief() -> Brief {
    Brief {
        endpoint: "00112233445566778899aabbccddeeff".parse().unwrap(),
        parent: None,
        find: false,
        no_push: false,
        copy: None,
        file: PathBuf::from("/tmp/sheprd-brief-1.md"),
        from: Some(Agent::Claude),
    }
}

#[gpui::test]
fn a_brief_rides_in_the_tab_and_its_line(cx: &mut gpui::TestAppContext) {
    use sheprd_chat_protocol::{EndpointId, brief::Delegation};
    let parent = Delegation {
        endpoint: EndpointId::random(),
        started_ms: 42,
    };
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    let requests = cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            let requests = start_background::mock_api_server(
                view,
                r#"{"id":"sheprd","result":{"type":"ok"}}"#,
            );
            view.chats.creator = Some("1234567890abcdef1234567890abcdef".parse().unwrap());
            view.chats.brief = Some(Brief {
                parent: Some(parent.clone()),
                find: false,
                ..brief()
            });
            view.start_chat_with_focus(Agent::Codex, None, None, false)
                .unwrap();
            view.chats.brief = None;
            requests
        })
    });
    let tab = peer.request();
    assert_eq!(tab["params"]["focus"], false);
    assert_eq!(
        tab["params"]["env"],
        json!({"HERDR_ACP": "/opt/herdr-acp", "SHEPRD_PI_PROGRAM": "pi",
                FILE_ENV: "/tmp/sheprd-brief-1.md",
                (EndpointId::CREATOR_ENV): "1234567890abcdef1234567890abcdef",
                (Delegation::ENV): serde_json::to_string(&parent).unwrap(),
                (sheprd_chat_protocol::ENDPOINT_ENV): brief().endpoint.as_str()})
    );
    let created = json!({"result":{"type":"tab_created",
        "tab":{"tab_id":"w1:t9"},"root_pane":{"pane_id":"w1:p9"}}});
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let id = tab["id"].as_str().unwrap().to_owned();
            view.live.script_response = Some((id, Some(Ok(created))));
            view.poll_chat_start(cx);
            assert!(view.pending_navigation.is_none());
            assert!(view.flash.is_none(), "{:?}", view.flash);
        })
    });
    cx.run_until_parked();
    let line = command_line(Agent::Codex, AgentChoice::Fixed, Some(&brief()), None);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["method"], "pane.send_input");
    assert_eq!(requests[0]["params"]["pane_id"], "w1:p9");
    assert_eq!(requests[0]["params"]["text"], line);
    assert_eq!(requests[0]["params"]["keys"], json!(["Enter"]));
    start_background::assert_no_shell_pane_input(&mut peer);
    // The line names the variable, never the file.
    assert!(!line.contains("sheprd-brief-1"), "{line}");
    if cfg!(unix) {
        assert_eq!(
            line,
            r#" sh -c 'exec "$HERDR_ACP" --brief-file "$SHEPRD_BRIEF_FILE" --brief-from claude codex'"#
        );
    }
}

/// A chat on an SSH host reads a copy of the brief there: until it has one
/// the start asks for it, naming the host, and starts nothing; with one, the
/// tab names the copy and the line hands it to the host's program.
#[gpui::test]
fn a_brief_starts_a_chat_on_an_ssh_host_from_its_copy(cx: &mut gpui::TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    let host = sheprd_client::ConnectTarget::Ssh {
        target: "host".into(),
        session: "default".into(),
    };
    let copied = Brief {
        copy: Some(brief::Copy {
            target: host.clone(),
            path: "/tmp/herdr-upload.abcdefabcdef/sheprd-brief-1.md".into(),
        }),
        ..brief()
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            view.endpoints[0].connection.target = host.clone();
            view.chats.brief = Some(brief());
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::BriefHost(target)) if target == host
            ));
            assert!(!view.chat_starting());
            // A copy on another host is no better.
            view.chats.brief = Some(Brief {
                copy: Some(brief::Copy {
                    target: sheprd_client::ConnectTarget::Ssh {
                        target: "elsewhere".into(),
                        session: "default".into(),
                    },
                    path: "/tmp/x.md".into(),
                }),
                ..brief()
            });
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::BriefHost(_))
            ));
            view.chats.brief = Some(copied.clone());
            view.start_chat(Agent::Claude, None, None).unwrap();
            view.chats.brief = None;
        })
    });
    let tab = peer.request();
    assert_eq!(
        tab["params"]["env"][FILE_ENV],
        "/tmp/herdr-upload.abcdefabcdef/sheprd-brief-1.md"
    );
    // The host's program is found there, never this machine's.
    assert!(tab["params"]["env"].get("HERDR_ACP").is_none());
    let line = start::remote_command_line(Agent::Claude, Some(&copied), PiProgram::default());
    assert!(
        line.contains(r#"exec "$p" --brief-file "$SHEPRD_BRIEF_FILE" --brief-from claude claude;"#),
        "{line}"
    );
    assert!(!line.contains("sheprd-brief-1"), "{line}");
}

/// A brief on this machine is not one a chat elsewhere can read, and a copy
/// elsewhere is not one a chat here can.
#[test]
fn a_brief_is_readable_where_its_file_is() {
    let host = sheprd_client::ConnectTarget::Ssh {
        target: "host".into(),
        session: "default".into(),
    };
    assert!(brief().readable_on(&sheprd_client::ConnectTarget::Local));
    assert!(!brief().readable_on(&host));
    let copied = Brief {
        copy: Some(brief::Copy {
            target: host.clone(),
            path: "/tmp/herdr-upload.abcdefabcdef/b.md".into(),
        }),
        ..brief()
    };
    assert!(copied.readable_on(&host));
    assert!(!copied.readable_on(&sheprd_client::ConnectTarget::Local));
    assert_eq!(
        copied.args(),
        [
            "--brief-file",
            "/tmp/herdr-upload.abcdefabcdef/b.md",
            "--brief-from",
            "claude"
        ]
    );
    // A host's shell reads the variable POSIX-style, whatever this machine runs.
    assert_eq!(
        copied.remote_words(),
        r#"--brief-file "$SHEPRD_BRIEF_FILE" --brief-from claude "#
    );
}

#[test]
fn without_a_brief_the_line_is_unchanged() {
    if cfg!(unix) {
        assert_eq!(
            command_line(Agent::Codex, AgentChoice::Open, None, None),
            r#" sh -c 'exec "$HERDR_ACP" --choose codex'"#
        );
    }
}

#[test]
fn a_brief_keeps_agent_switching_when_open() {
    let line = command_line(Agent::Codex, AgentChoice::Open, Some(&brief()), None);
    if cfg!(unix) {
        assert_eq!(
            line,
            r#" sh -c 'exec "$HERDR_ACP" --choose --brief-file "$SHEPRD_BRIEF_FILE" --brief-from claude codex'"#
        );
    } else {
        assert_eq!(
            line,
            "& $env:HERDR_ACP --choose --brief-file $env:SHEPRD_BRIEF_FILE --brief-from claude codex"
        );
    }
}

/// An older `sheprd-acp` would refuse `--brief-file` and start nothing, so
/// a brief is handed only to a program whose help lists the option.
#[cfg(unix)]
#[test]
fn only_a_program_that_takes_briefs_is_given_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = |name: &str, help: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho '{help}'\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let current = program(
        "current",
        "  --brief-file PATH  Send PATH as the first prompt",
    );
    assert!(start::takes_briefs(&current));
    let older = program("older", "  --choose  Let clients switch agents");
    assert!(!start::takes_briefs(&older));
    assert!(!start::takes_briefs(std::path::Path::new(
        "/nonexistent/sheprd-acp"
    )));
}

/// An older local `sheprd-acp` refuses a local brief, while a chat on
/// another host still asks for a copy there and starts from it, because
/// this machine's program never runs that chat.
#[gpui::test]
fn an_older_local_program_refuses_local_briefs_but_not_remote_chats(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    let host = sheprd_client::ConnectTarget::Ssh {
        target: "host".into(),
        session: "default".into(),
    };
    let copied = Brief {
        copy: Some(brief::Copy {
            target: host.clone(),
            path: "/tmp/herdr-upload.abcdefabcdef/sheprd-brief-1.md".into(),
        }),
        ..brief()
    };
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            super::start::local_window(view, &peer, cx);
            view.chats.program_briefs = false;
            view.chats.brief = Some(brief());
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::BriefUnsupported)
            ));
            // On an SSH host the local helper is irrelevant; it asks for the
            // remote copy and starts once the copy is in place.
            view.endpoints[0].connection.target = host.clone();
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::BriefHost(target)) if target == host
            ));
            view.chats.brief = Some(copied);
            view.start_chat(Agent::Claude, None, None).unwrap();
            view.chats.brief = None;
        })
    });
}

/// A new worktree's chat gets its task as its first prompt, not as a brief:
/// it is told the task's name, to report to the chat that set it.
#[gpui::test]
fn a_chat_given_its_task_as_a_prompt_is_told_its_name(cx: &mut gpui::TestAppContext) {
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.chats.home.task = Some("Fix the relay".into());
            assert!(!view.chat_env(None).contains_key(EndpointId::TASK_ENV));
            view.chats.creator = Some("1234567890abcdef1234567890abcdef".parse().unwrap());
            assert_eq!(
                view.chat_env(None).get(EndpointId::TASK_ENV).unwrap(),
                "Fix the relay"
            );
        })
    });
}
