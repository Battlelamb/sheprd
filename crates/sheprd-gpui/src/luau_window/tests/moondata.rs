#![allow(clippy::unwrap_used)]
//! Run the staged shell and dashboard through Moonframe's real message router.
use crate::luau_window::tests::data;
use moonframe::moonframe_core::{Action, Data, Node, Roots, Workspace};
use serde_json::{Value, json};
use std::path::Path;

fn button<'a>(node: &'a Node, label: &str) -> Option<&'a Action> {
    match node {
        Node::Button(b) if b.label == label || b.extras.tooltip.as_deref() == Some(label) => {
            b.action.as_ref()
        }
        Node::Stack(stack) if stack.extras.tooltip.as_deref() == Some(label) => {
            stack.action.as_ref()
        }
        Node::Stack(stack) => stack.children.iter().find_map(|child| button(child, label)),
        Node::Split(split) => split
            .panes
            .iter()
            .flat_map(|pane| &pane.children)
            .find_map(|child| button(child, label)),
        _ => None,
    }
}

fn click(ws: &mut Workspace, owner: &str, label: &str) {
    let slot = ws.slot(owner).unwrap();
    assert!(slot.error().is_none(), "{:?}", slot.error());
    let action = button(slot.view().unwrap(), label)
        .unwrap_or_else(|| panic!("missing {label}"))
        .clone();
    ws.dispatch(owner, &action);
}

fn request(ws: &mut Workspace) -> Data {
    let mut out = ws
        .take_outbox()
        .into_iter()
        .filter(|(name, _, _)| name == "sheprd_data");
    let (_, from, msg) = out.next().unwrap();
    assert_eq!(from, "dashboard");
    assert!(out.next().is_none());
    msg
}

fn activity() -> Value {
    json!({
        "workspaces":[{"id":"w1","label":"Dashboard integration","pr":"#437","endpoint":"local"}],
        "agents":[{"pane":"p1","title":"Review the changes","workspace_label":"Sheprd","status":"blocked"},
                  {"pane":"p2","status":"working"}],
    })
}

fn dashboard(ws: &Workspace) -> String {
    let slot = ws.slot("dashboard").unwrap();
    assert!(slot.error().is_none(), "{:?}", slot.error());
    format!("{:?}", slot.view().unwrap())
}

#[test]
fn moondata_dashboard_scopes_reads_to_a_visible_granted_window() {
    let root = Path::new(env!("OUT_DIR")).join("moondata-app");
    assert!(root.join("providers/sheprd_data/provider.toml").is_file());
    let mut ws = Workspace::open_with_capabilities(
        Roots::new([root]),
        true,
        None,
        [("moondata".to_owned(), true)].into(),
    );
    ws.set_host("sheprd", data(&activity()));
    assert!(
        !ws.take_outbox()
            .iter()
            .any(|(name, _, _)| name == "sheprd_data")
    );
    click(&mut ws, "shell", "Dashboard");
    let catalog = request(&mut ws);
    let token = catalog.get("window").unwrap().as_str().unwrap();
    let mut reply = json!({
        "window": token, "catalog": {}, "results": {},
        "packages":{"github":{"allowed":false,"fingerprint":"saved","target":"https://www.githubstatus.com/api/v2/components.json","fields":["name","status"],"ttl":300}}
    });
    ws.set_host("sheprd_data", data(&reply));
    let view = dashboard(&ws);
    for label in [
        "Review the changes",
        "Dashboard integration",
        "#437",
        "Allow read",
    ] {
        assert!(view.contains(label), "missing {label}");
    }
    ws.send("dashboard", "dashboard", "refresh".into());
    assert!(ws.take_outbox().is_empty());
    click(&mut ws, "dashboard", "Allow read");
    assert_eq!(
        request(&mut ws),
        data(&json!({"grant":"github","allow":true,"fingerprint":"saved"}))
    );
    reply["packages"]["github"]["allowed"] = true.into();
    reply["window"] = "another".into();
    ws.set_host("sheprd_data", data(&reply));
    assert!(ws.take_outbox().is_empty());
    reply["window"] = token.into();
    ws.set_host("sheprd_data", data(&reply));
    assert_eq!(
        request(&mut ws),
        data(&json!({"window":token,"sources":["github"],"refresh":false}))
    );
    assert!(dashboard(&ws).contains("Checking GitHub"));
    reply["results"]["github"] = json!({"rows":[{"name":"Actions","status":"partial_outage"},{"name":"Visit www.githubstatus.com for more information","status":"operational"}]});
    ws.set_host("sheprd_data", data(&reply));
    let view = dashboard(&ws);
    assert!(view.contains("partial outage") && view.contains("PR updates may be delayed"));
    assert!(!view.contains("Visit www.githubstatus.com"));
    click(&mut ws, "dashboard", "Show all services");
    assert!(dashboard(&ws).contains("Collapse service list"));
    click(&mut ws, "dashboard", "Collapse service list");
    assert!(dashboard(&ws).contains("partial outage"));
    ws.set_host("sheprd", data(&json!({"agents":[],"workspaces":[]})));
    assert!(!dashboard(&ws).contains("PR updates may be delayed"));
    assert!(ws.take_outbox().is_empty());
    ws.send("dashboard", "dashboard", "refresh".into());
    assert_eq!(request(&mut ws).get("refresh"), Some(&Data::Bool(true)));
    reply["results"]["github"]["error"] = "Offline".into();
    ws.set_host("sheprd_data", data(&reply));
    let view = dashboard(&ws);
    assert!(
        view.contains("Offline") && view.contains("Actions") && !view.contains("Checking GitHub")
    );
    click(&mut ws, "dashboard", "Manage access");
    click(&mut ws, "dashboard", "Revoke read");
    assert_eq!(
        request(&mut ws),
        data(&json!({"grant":"github","allow":false,"fingerprint":"saved"}))
    );
    click(&mut ws, "shell", "Dashboard");
    assert!(matches!(request(&mut ws).get("sources"),Some(Data::Map(m)) if m.is_empty()));
    ws.set_host("sheprd_data", data(&reply));
    ws.send("dashboard", "dashboard", "refresh".into());
    assert!(ws.take_outbox().is_empty());
    assert!(!dashboard(&ws).contains("Actions"));
}

#[test]
fn moondata_dashboard_pages_waiting_agents_and_follows_their_panes() {
    let root = Path::new(env!("OUT_DIR")).join("moondata-app");
    let mut ws = Workspace::open_with_capabilities(
        Roots::new([root]),
        true,
        None,
        [("moondata".to_owned(), true)].into(),
    );
    let agents: Vec<_> = (1..=7)
        .map(|n| {
            json!({
                "pane": format!("p{n}"), "title": format!("Task {n}"),
                "status": "blocked", "endpoint": "remote", "host": "build-box",
            })
        })
        .collect();
    ws.set_host("sheprd", data(&json!({"agents": agents, "workspaces": []})));
    click(&mut ws, "shell", "Dashboard");
    request(&mut ws);
    let first = dashboard(&ws);
    assert!(first.contains("Task 1") && !first.contains("Task 7"));
    click(&mut ws, "dashboard", "Next page");
    let last = dashboard(&ws);
    assert!(last.contains("Task 7") && !last.contains("Task 1"));
    click(&mut ws, "dashboard", "Task 7");
    assert_eq!(
        ws.take_outbox(),
        vec![(
            "sheprd".to_owned(),
            "dashboard".to_owned(),
            data(&json!({"focus_pane": "p7", "endpoint": "remote"})),
        )]
    );
    ws.set_host("sheprd", data(&activity()));
    let short = dashboard(&ws);
    assert!(short.contains("Review the changes") && !short.contains("Next page"));
}

// Exercise the same line protocol as the process provider. A missing publication
// must fail the test promptly, even when the Python process is still running.
#[test]
fn moondata_dashboard_accepts_real_grant_and_revoke_while_open() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    struct Provider(Child);
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let python = if cfg!(windows) { "python" } else { "python3" };
    let runtime = sheprd_client::new_command(python)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["-I", "-B", "moonframe/moonframe_root.py", "--offline"])
        .output()
        .unwrap();
    assert!(
        runtime.status.success(),
        "{}",
        String::from_utf8_lossy(&runtime.stderr)
    );

    let profile = tempfile::tempdir().unwrap();
    let root = Path::new(env!("OUT_DIR")).join("moondata-app");
    let mut provider = Provider(
        sheprd_client::new_command(python)
            .current_dir(root.join("providers/sheprd_data"))
            .args(["-I", "-B", "data.py"])
            .env(
                "MOONFRAME_ROOT",
                String::from_utf8(runtime.stdout).unwrap().trim(),
            )
            .env("HOME", profile.path())
            .env("XDG_CONFIG_HOME", profile.path())
            .env("XDG_STATE_HOME", profile.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let output = provider.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let receive = |ws: &mut Workspace| {
        let line = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        ws.set_host("sheprd_data", data(&reply));
        reply
    };
    let mut exchange = |ws: &mut Workspace, actual: Data, message: Value| {
        // Send only an exact match for the actual button message. A changed
        // selection must never accidentally turn this test into a network read.
        assert_eq!(actual, data(&message));
        let envelope = json!({"from":"dashboard", "message":message});
        writeln!(provider.0.stdin.as_mut().unwrap(), "{envelope}").unwrap();
        receive(ws)
    };

    let mut ws = Workspace::open_with_capabilities(
        Roots::new([root]),
        true,
        None,
        [("moondata".to_owned(), true)].into(),
    );
    receive(&mut ws);
    click(&mut ws, "shell", "Dashboard");
    let catalog = request(&mut ws);
    let window = catalog.get("window").unwrap().as_str().unwrap().to_owned();
    assert!(!window.is_empty());
    let reply = exchange(
        &mut ws,
        catalog,
        json!({"window":window,"sources":{},"refresh":false}),
    );
    assert_eq!(reply["window"], window);
    let fingerprint = &reply["packages"]["github"]["fingerprint"];
    let mut permission = |ws: &mut Workspace, allow: bool| {
        click(
            ws,
            "dashboard",
            if allow { "Allow read" } else { "Revoke read" },
        );
        let command = request(ws);
        exchange(
            ws,
            command,
            json!({"grant":"github","allow":allow,"fingerprint":fingerprint}),
        )
    };
    let granted = permission(&mut ws, true);
    assert_eq!(granted["window"], window);
    assert_eq!(granted["packages"]["github"]["allowed"], true);

    // Leave the automatic HTTPS read in flight at the router boundary.
    assert_eq!(
        request(&mut ws),
        data(&json!({"window":window,"sources":["github"],"refresh":false}))
    );
    assert!(dashboard(&ws).contains("Checking GitHub"));
    click(&mut ws, "dashboard", "Manage access");
    let revoked = permission(&mut ws, false);
    assert_eq!(revoked["window"], window);
    assert_eq!(revoked["packages"]["github"]["allowed"], false);
    let view = dashboard(&ws);
    assert!(
        view.contains("Allow read")
            && !view.contains("Checking GitHub")
            && !view.contains("Manage access")
    );
    assert!(ws.take_outbox().is_empty());
}
