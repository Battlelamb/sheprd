//! Starting a new chat: finding `herdr-acp`, the tab it runs in, the fixed
//! line typed there, and the ways a start is refused.

use super::*;
use crate::{
    NavigationTarget, SheprdWindow,
    chat::{
        Program,
        start::{self, AgentChoice, PROGRAM_ENV, command_line, locate_in, tab_params},
    },
    sidebar::layout_tests::{
        assert_operation_status_visible, fixture_window, full_draw, status_bar_fixture,
    },
    window::MockPeer,
    worktree_scripts::tests::connect,
};
use serde_json::json;
use sheprd_chat_protocol::{Agent, PiProgram};
use sheprd_client::protocol::{ClientMessage as DaemonMessage, ClientPaneInputEvent};
use std::path::Path;

fn program(dir: &Path) -> PathBuf {
    let path = dir.join(if cfg!(windows) {
        "herdr-acp.exe"
    } else {
        "herdr-acp"
    });
    std::fs::write(&path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

#[test]
fn the_program_beside_the_app_wins_over_path() {
    let app = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let on_path = program(elsewhere.path());
    let exe = app.path().join("Herdr");
    let path = std::env::join_paths([elsewhere.path()]).unwrap();
    assert_eq!(locate_in(Some(&exe), Some(&path)), Some(on_path));
    let beside = program(app.path());
    assert_eq!(locate_in(Some(&exe), Some(&path)), Some(beside));
    assert_eq!(locate_in(None, None), None);
}

#[cfg(unix)]
#[test]
fn a_linked_app_finds_the_program_beside_its_real_file() {
    let real = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let beside = program(real.path());
    std::fs::write(real.path().join("herdr-gpui"), "").unwrap();
    let link = bin.path().join("herdr-gpui");
    std::os::unix::fs::symlink(real.path().join("herdr-gpui"), &link).unwrap();
    assert_eq!(
        locate_in(Some(&link), None),
        Some(std::fs::canonicalize(beside).unwrap())
    );
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_run_is_not_the_program() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = program(dir.path());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(locate_in(Some(&dir.path().join("Herdr")), None), None);
}

#[test]
fn the_typed_line_names_only_the_agent() {
    for agent in Agent::ALL {
        let line = command_line(*agent, AgentChoice::Open, None, None);
        assert!(line.contains(PROGRAM_ENV));
        assert!(line.ends_with(&format!("{agent}'")) || line.ends_with(agent.name()));
        assert!(!line.contains('/'), "{line}");
    }
    if cfg!(unix) {
        assert_eq!(
            command_line(Agent::Claude, AgentChoice::Open, None, None),
            r#" sh -c 'exec "$HERDR_ACP" --choose claude'"#
        );
        assert_eq!(
            command_line(Agent::Antigravity, AgentChoice::Open, None, None),
            r#" sh -c 'exec "$HERDR_ACP" --choose antigravity'"#
        );
    } else {
        assert_eq!(
            command_line(Agent::Claude, AgentChoice::Open, None, None),
            "& $env:HERDR_ACP --choose claude"
        );
        assert_eq!(
            command_line(Agent::Antigravity, AgentChoice::Open, None, None),
            "& $env:HERDR_ACP --choose antigravity"
        );
    }
}

#[test]
fn the_tab_carries_the_program_in_its_environment() {
    let none = std::collections::BTreeMap::new();
    let params = tab_params(
        "w1",
        Some("/repo"),
        Agent::Codex,
        Some(Path::new("/opt/herdr-acp")),
        &none,
        true,
    );
    assert_eq!(
        params,
        json!({"workspace_id": "w1", "label": "Codex", "focus": true, "cwd": "/repo",
            "env": {"HERDR_ACP": "/opt/herdr-acp"}})
    );
    let params = tab_params(
        "w1",
        None,
        Agent::Codex,
        Some(Path::new("/opt/herdr-acp")),
        &none,
        true,
    );
    assert!(params.get("cwd").is_none());
    // A remote chat's tab carries no local path.
    assert!(
        tab_params("w1", None, Agent::Codex, None, &none, true)
            .get("env")
            .is_none()
    );
}

#[test]
fn the_chat_environment_goes_with_every_chat_tab() {
    let extra = std::collections::BTreeMap::from([
        ("GH_HOST".to_owned(), "mycompany.ghe.com".to_owned()),
        (
            "ANTHROPIC_BASE_URL".to_owned(),
            "https://llm.example.com".to_owned(),
        ),
    ]);
    let local = tab_params(
        "w1",
        None,
        Agent::Claude,
        Some(Path::new("/opt/herdr-acp")),
        &extra,
        true,
    );
    assert_eq!(
        local["env"],
        json!({"GH_HOST": "mycompany.ghe.com", "ANTHROPIC_BASE_URL": "https://llm.example.com",
            "HERDR_ACP": "/opt/herdr-acp"})
    );
    // On an SSH host too, without the local program.
    let remote = tab_params("w1", None, Agent::Copilot, None, &extra, true);
    assert_eq!(remote["env"]["GH_HOST"], "mycompany.ghe.com");
    assert!(remote["env"].get("HERDR_ACP").is_none());
}

#[test]
fn a_remote_line_finds_the_hosts_own_program() {
    let line = start::remote_command_line(Agent::Opencode, None, PiProgram::PiBolt);
    assert!(line.starts_with(" env SHEPRD_PI_PROGRAM=pi-bolt sh -c '"));
    assert!(line.ends_with("exit 127'"));
    assert!(line.contains("$HOME/.herdr/bin/herdr-acp"));
    assert!(line.contains("exec \"$p\" opencode"));
    // The host's program may predate switching agents.
    assert!(!line.contains("--choose"));
    // The matched-version remote install path is quoted inside the script;
    // the outer shell must preserve that quoting rather than terminate it.
    assert!(line.contains("herdr-remote-control/bin/"));
}

/// A window on a local daemon this user owns, with `program` found.
pub(super) fn local_window(
    view: &mut SheprdWindow,
    peer: &MockPeer,
    cx: &mut gpui::Context<SheprdWindow>,
) {
    connect(view, peer, cx);
    view.config.features.acp_chats = true;
    view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Local;
    view.live.local_daemon_peer = true;
    view.endpoints[0].live = view.live.clone();
    view.chats.program = Program::Found(PathBuf::from("/opt/herdr-acp"));
    view.chats.program_briefs = true;
}

#[gpui::test]
fn worktree_chat_uses_the_clicked_checkout_not_an_inactive_shell(cx: &mut gpui::TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            let id = view.endpoints[0].id.clone();
            view.chats.agents.record(&id, vec![Agent::Claude]);
            let snapshot = Arc::make_mut(view.live.snapshot.as_mut().unwrap());
            let mut checkout = crate::sidebar::layout_tests::snapshot(5)
                .workspaces
                .remove(4);
            checkout.active_tab_id = "active".into();
            snapshot.workspaces.push(checkout);
            for (tab, cwd) in [
                ("active", "/trees/sidebar-child/src"),
                ("inactive", "/other-repo"),
            ] {
                let mut pane = snapshot.panes[0].clone();
                pane.workspace_id = "w4".into();
                pane.pane_id = format!("w4:{tab}");
                pane.tab_id = tab.into();
                pane.focused = false;
                pane.foreground_cwd = Some(cwd.into());
                snapshot.panes.push(pane);
            }
            view.open_workspace_menu("w4", Default::default(), window, cx);
        });
        full_draw(window, cx).clear(cx);
    });
    let chat = cx.debug_bounds("workspace-menu-New Chat").unwrap();
    cx.simulate_click(chat.center(), Default::default());
    let tab = peer.request();
    assert_eq!(tab["params"]["workspace_id"], "w4");
    assert_eq!(tab["params"]["cwd"], "/trees/sidebar-child");
}

#[gpui::test]
fn a_chat_carries_the_configured_pi_program_in_its_environment(cx: &mut gpui::TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = status_bar_fixture(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            view.config.chat.pi_program = PiProgram::PiBolt;
            view.start_chat(Agent::Claude, None, None).unwrap();
        })
    });
    let tab = peer.request();
    assert_eq!(tab["params"]["env"]["SHEPRD_PI_PROGRAM"], json!("pi-bolt"));
}

#[gpui::test]
fn a_dispatched_chat_carries_the_pi_program_choice(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = status_bar_fixture(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            // The orchestrator's Run-in-Chat dispatch starts its chats from
            // the same environment every other launch path carries.
            let chats = view.orchestrator_chats().unwrap();
            assert_eq!(
                chats
                    .env
                    .get(sheprd_chat_protocol::PI_PROGRAM_ENV)
                    .map(String::as_str),
                Some("pi")
            );
            view.config.chat.pi_program = PiProgram::Pig;
            let chats = view.orchestrator_chats().unwrap();
            assert_eq!(
                chats
                    .env
                    .get(sheprd_chat_protocol::PI_PROGRAM_ENV)
                    .map(String::as_str),
                Some("pig")
            );
        })
    });
}

#[gpui::test]
fn a_new_chat_opens_a_tab_and_types_the_fixed_line(cx: &mut gpui::TestAppContext) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = status_bar_fixture(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            assert!(view.can_start_chat());
            view.start_chat(Agent::Claude, None, None).unwrap();
            // One tab opens at a time, a script's included.
            assert!(view.script_slot_busy());
            assert_eq!(
                view.script_slot_status().as_deref(),
                Some("Opening chat tab...")
            );
            assert!(matches!(
                view.start_chat(Agent::Codex, None, None),
                Err(start::Error::SlotBusy)
            ));
        })
    });
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert_operation_status_visible(&view, cx);
    let tab = peer.request();
    assert_eq!(tab["method"], "tab.create");
    assert_eq!(
        tab["params"],
        json!({"workspace_id": "w1", "label": "Claude", "focus": true, "cwd": "/repo",
            "env": {"HERDR_ACP": "/opt/herdr-acp", "SHEPRD_PI_PROGRAM": "pi"}})
    );
    let created = json!({"result":{"type":"tab_created",
        "tab":{"tab_id":"w1:t9"},"root_pane":{"pane_id":"w1:p9"}}});
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let id = tab["id"].as_str().unwrap().to_owned();
            view.live.script_response = Some((id, Some(Ok(created))));
            view.poll_chat_start(cx);
            assert!(!view.chat_starting());
            assert!(view.script_slot_status().is_none());
            assert!(view.flash.is_none(), "{:?}", view.flash);
            // Shown at once on a ready surface, or once it is ready.
            assert!(
                view.pending_navigation.is_none()
                    || view.pending_navigation == Some(NavigationTarget::Tab("w1:t9".into()))
            );
        })
    });
    cx.update(|window, cx| full_draw(window, cx).clear(cx));
    assert!(cx.debug_bounds("tab-operation-status").is_none());
    let typed = std::iter::repeat_with(|| peer.receive())
        .take(8)
        .find(|message| matches!(message, DaemonMessage::ClientShellPaneInput { .. }));
    assert_eq!(
        typed.unwrap(),
        DaemonMessage::ClientShellPaneInput {
            pane_id: "w1:p9".into(),
            events: vec![
                // The fixture's program was never asked for its help.
                ClientPaneInputEvent::TextCommit(command_line(
                    Agent::Claude,
                    AgentChoice::Fixed,
                    None,
                    None
                )),
                crate::menu::enter_key(),
            ],
        }
    );
}

#[gpui::test]
fn a_refused_chat_explains_the_tab_operation_is_still_pending(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            view.start_chat(Agent::Claude, None, None).unwrap();
            view.start_chat_or_flash(Agent::Antigravity, cx);
            let (flash, _) = view.flash.as_ref().unwrap();
            assert_eq!(flash, &crate::window::Flash::hint(flash.text.clone()));
            assert!(flash.text.contains("This chat has not started"));
        })
    });
}

#[gpui::test]
fn starting_and_finishing_a_chat_notifies_the_window_for_status_bar_redraws(
    cx: &mut gpui::TestAppContext,
) {
    let mut peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = status_bar_fixture(cx);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
        })
    });
    cx.run_until_parked();

    let notified = std::rc::Rc::new(std::cell::Cell::new(0usize));
    let count = notified.clone();
    let _observer = cx.update(|_, cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)));

    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.start_chat_or_flash(Agent::Claude, cx);
        })
    });
    let after_start = notified.get();
    assert!(
        after_start > 0,
        "starting a chat must notify the window to show status"
    );
    assert_operation_status_visible(&view, cx);

    let tab = peer.request();
    let created = json!({"result":{"type":"tab_created",
        "tab":{"tab_id":"w1:t9"},"root_pane":{"pane_id":"w1:p9"}}});
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            let id = tab["id"].as_str().unwrap().to_owned();
            view.live.script_response = Some((id, Some(Ok(created))));
            view.poll_chat_start(cx);
        })
    });
    assert!(
        notified.get() > after_start,
        "completing a chat start must notify the window to clear status"
    );
    assert!(cx.debug_bounds("tab-operation-status").is_none());
}

#[gpui::test]
fn a_chat_does_not_start_without_the_program_or_a_reachable_host(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            view.chats.program = Program::Missing;
            assert!(!view.can_start_chat());
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::ProgramMissing)
            ));
            view.chats.program = Program::Looking;
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::ProgramUnknown)
            ));
            view.chats.program = Program::Found(PathBuf::from("/opt/herdr-acp"));
            // An SSH host starts its own program, found there.
            view.endpoints[0].connection.target = sheprd_client::ConnectTarget::Ssh {
                target: "host".into(),
                session: "default".into(),
            };
            assert!(view.can_start_chat());
            // A socket by path may be another host's, with no way to reach it.
            view.endpoints[0].connection.target =
                sheprd_client::ConnectTarget::Socket(PathBuf::from("/tmp/herdr.sock"));
            assert!(!view.can_start_chat());
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::NotLocal)
            ));
            assert!(!view.chat_starting());
        })
    });
}

#[gpui::test]
fn a_start_from_a_replaced_connection_types_nothing(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            view.start_chat(Agent::Gemini, None, None).unwrap();
            view.endpoints[0].generation += 1;
            view.poll_chat_start(cx);
            assert!(!view.chat_starting());
            assert!(view.flash.is_some(), "the user is told it did not start");
        })
    });
}

#[gpui::test]
fn an_agent_the_host_lacks_does_not_start(cx: &mut gpui::TestAppContext) {
    let peer = MockPeer::advertising(&["tab.create"]);
    let (view, cx) = cx.add_window_view(fixture_window);
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            local_window(view, &peer, cx);
            let id = view.endpoints[0].id.clone();
            view.chats.agents.record(&id, vec![Agent::Opencode]);
            assert!(matches!(
                view.start_chat(Agent::Claude, None, None),
                Err(start::Error::AgentMissing(Agent::Claude))
            ));
            assert!(!view.chat_starting());
        })
    });
}

#[test]
fn a_fixed_choice_starts_the_agent_alone() {
    if cfg!(unix) {
        assert_eq!(
            command_line(Agent::Codex, AgentChoice::Fixed, None, None),
            r#" sh -c 'exec "$HERDR_ACP" codex'"#
        );
    }
}
