use super::*;
use crate::pod::Pod;
use sheprd_chat_protocol::EndpointId;
use sheprd_memory::Checkout;

fn setup(dir: &std::path::Path, agent: &str) -> Harness {
    let mut h = ready();
    h.session.config.cwd = dir.to_owned();
    h.session.config.agent = agent.into();
    let checkout = Checkout::read(dir).unwrap();
    h.session.pod = Pod::at(
        dir,
        &EndpointId::random(),
        agent,
        checkout,
        &dir.join("state/pod.sqlite3"),
    );
    assert!(h.session.pod.is_some());
    h
}

#[test]
fn two_live_chats_discover_edits_show_a_rail_and_can_leave_without_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let mut a = setup(root, "Codex");
    let mut b = setup(root, "Claude");
    prompt(&mut a, 0, "raise timeout");
    a.update(json!({"sessionUpdate":"tool_call","toolCallId":"a","kind":"edit","title":"Edit defaults","status":"completed","locations":[{"path":"defaults.rs"}]}));
    b.command(
        0,
        Command::Prompt {
            origin: None,
            text: "lower cap".into(),
            attachments: vec![],
        },
    );
    let sent = b.last_request("session/prompt");
    let turn = sent["id"].as_i64().unwrap();
    assert!(
        sent["params"]["prompt"][0]["text"]
            .as_str()
            .unwrap()
            .contains("defaults.rs")
    );
    assert_eq!(b.transcript().rail_panels[0].title, "Pod activity");
    b.update(json!({"sessionUpdate":"tool_call","toolCallId":"b","kind":"edit","title":"Edit defaults","status":"completed","locations":[{"path":"defaults.rs"}]}));
    a.session.poll_pod(std::time::Instant::now(), true);
    assert_eq!(
        a.transcript().rail_panels[0].badge.as_ref().unwrap().text,
        "Overlap"
    );
    let panel = &a.transcript().rail_panels[0];
    panel.validate().unwrap();
    let sheprd_chat_protocol::RailComponent::Group { title, items, .. } = &panel.body[0] else {
        panic!("expected grouped roster")
    };
    assert_eq!(title, "defaults.rs");
    assert_eq!(items.len(), 2);
    assert!(items[0].label.starts_with("Codex"));
    assert!(items[1].label.starts_with("Claude"));
    assert!(
        items
            .iter()
            .all(|item| !item.interactive && item.badge.as_ref().unwrap().text == "Edited")
    );
    let Some(sheprd_chat_protocol::RailComponent::Actions { buttons }) = panel.body.last() else {
        panic!()
    };
    assert!(
        matches!(&buttons[1].action,sheprd_chat_protocol::RailAction::Send {prompt} if prompt=="/pod off")
    );
    let before = b.sent().len();
    for text in ["/pod", "/pod off"] {
        b.command(
            0,
            Command::Prompt {
                origin: None,
                text: text.into(),
                attachments: vec![],
            },
        );
    }
    assert_eq!(b.sent().len(), before);
    assert_eq!(b.session.turn, Some(turn));
    assert!(b.transcript().rail_panels.is_empty());
    a.session.poll_pod(std::time::Instant::now(), true);
    assert!(a.transcript().rail_panels.is_empty());
}

#[test]
fn pod_questions_go_to_the_existing_agent_and_survive_command_refresh() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    let mut h = setup(root, "Codex");
    h.update(json!({"sessionUpdate":"available_commands_update","availableCommands":[{"name":"help","description":"Help"}]}));
    let names = h
        .transcript()
        .commands
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["help", "pod"]);
    h.command(
        0,
        Command::Prompt {
            origin: None,
            text: "/pod Who owns the timeout?".into(),
            attachments: vec![],
        },
    );
    let sent = h.last_request("session/prompt");
    let blocks = sent["params"]["prompt"].as_array().unwrap();
    assert!(
        blocks[0]["text"]
            .as_str()
            .unwrap()
            .contains("Virtual pod coordination")
    );
    assert_eq!(
        blocks.last().unwrap()["text"],
        "About our virtual pod: Who owns the timeout?"
    );
}

#[test]
fn pods_stay_off_until_an_attached_client_opts_in() {
    let mut h = ready();
    h.session.config.listens = true;
    h.session.prepare_pod(&EndpointId::random());
    let _client = h.subscribe(1, false, None);
    assert!(h.session.pod.is_none());
    assert!(h.session.pod_context().is_none());
    assert!(!h.transcript().commands.iter().any(|cmd| cmd.name == "pod"));
    let before = h.sent().len();
    h.command(
        1,
        Command::Prompt {
            origin: None,
            text: "/pod on".into(),
            attachments: vec![],
        },
    );
    assert_eq!(before, h.sent().len());
    assert!(h.session.pod.is_none());
    assert!(h.session.next_pod.is_none());
}

#[test]
fn last_opted_in_desktop_withdraws_activity_and_removes_command() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".git")).unwrap();
    let mut h = setup(root, "Codex");
    let mut peer = setup(root, "Claude");
    peer.session.pod.as_mut().unwrap().active().unwrap();
    let _first = h.subscribe(1, false, None);
    let _second = h.subscribe(2, false, None);
    h.session.config.listens = true;
    h.session.prepare_pod(&EndpointId::random());
    for conn in [1, 2] {
        h.command(conn, Command::SetVirtualPods { on: true });
    }
    h.update(json!({"sessionUpdate":"available_commands_update","availableCommands":[]}));
    prompt(&mut h, 1, "edit settings");
    assert!(h.transcript().commands.iter().any(|cmd| cmd.name == "pod"));
    let peers = || peer.session.pod.as_ref().unwrap().peers().unwrap();
    assert!(!peers().is_empty());
    h.command(1, Command::SetVirtualPods { on: false });
    assert!(h.session.pod.is_some());
    h.input(Input::Detach(ConnId(2)));
    assert!(h.session.pod.is_none());
    assert!(peers().is_empty());
    assert!(h.session.next_pod.is_none());
    assert!(!h.transcript().commands.iter().any(|cmd| cmd.name == "pod"));
}
