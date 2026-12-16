//! Exercise planning and the staged check through the shipped command.
#![allow(clippy::unwrap_used)]
use sheprd_chat_protocol::{AGENT_CHAT_ENV, EndpointId};
use sheprd_memory::{
    Checkout,
    pod::{Action, Ledger, Member},
};
use uuid::Uuid;

#[test]
fn cli_pod_checks_only_other_chats_and_never_changes_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let run = |args: &[&str]| {
        let output = sheprd_client::new_command("git")
            .current_dir(cwd)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", cwd.join("empty"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    };
    run(&["init", "-q", "-b", "main"]);
    std::fs::write(cwd.join("net.rs"), "const TIMEOUT: u32 = 15;").unwrap();
    run(&["add", "net.rs"]);
    let before = run(&["ls-files", "-s"]);
    let checkout = Checkout::read(cwd).unwrap();
    let state = cwd.join("state");
    let db = sheprd_memory::path_in(&state.join("herdr/gpui"), &checkout.common_dir)
        .with_file_name("pod.sqlite3");
    let disabled = sheprd_client::new_command(env!("CARGO_BIN_EXE_sheprd-acp"))
        .env("XDG_STATE_HOME", &state)
        .current_dir(cwd)
        .args(["pod", "status"])
        .output()
        .unwrap();
    assert!(!disabled.status.success());
    assert!(String::from_utf8_lossy(&disabled.stderr).contains("Settings → Labs"));
    assert!(!db.exists());
    let mut ledger = Ledger::open(&db).unwrap();
    let id = EndpointId::random();
    let key = |s: &str| {
        Uuid::new_v5(&Uuid::NAMESPACE_URL, s.as_bytes())
            .simple()
            .to_string()
    };
    let me = Member {
        host: None,
        chat: key(id.as_str()),
        branch: "main".into(),
        agent: "Claude".into(),
        worktree: key(checkout.git_dir.to_str().unwrap()),
    };
    let peer = Member {
        chat: "another".into(),
        agent: "Codex".into(),
        ..me.clone()
    };
    let time = chrono::Utc::now().timestamp();
    ledger
        .record(&me, &Action::Active, &[(String::new(), None)], time)
        .unwrap();
    ledger
        .record(
            &peer,
            &Action::Edit,
            &[("net.rs".into(), Some("TIMEOUT".into()))],
            time,
        )
        .unwrap();
    // The command must recognize the host's checkout even from a subdirectory.
    let subdir = cwd.join("src");
    std::fs::create_dir(&subdir).unwrap();
    let check = |dir: &std::path::Path, args: &[&str]| {
        let output = sheprd_client::new_command(env!("CARGO_BIN_EXE_sheprd-acp"))
            .env(AGENT_CHAT_ENV, id.as_str())
            .env("XDG_STATE_HOME", &state)
            .current_dir(dir)
            .args(["pod", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout).unwrap()
    };
    assert!(check(cwd, &["plan", "net.rs", "LIMIT"]).is_empty());
    assert_eq!(
        check(cwd, &["plan", "net.rs", "TIMEOUT"])[0]["member"]["agent"],
        "Codex"
    );
    let groups = check(cwd, &["groups"]);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[1]["symbol"], "TIMEOUT");
    assert_eq!(groups[1]["members"].as_array().unwrap().len(), 2);
    let hits = check(cwd, &["staged"]);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["path"], "net.rs");
    assert_eq!(check(&subdir, &["staged"]), hits);
    assert!(check(&subdir, &["plan", "other.rs"]).is_empty());
    let events = check(cwd, &["status"]);
    assert!(events.iter().any(|event| {
        event["member"]["chat"] == me.chat
            && std::path::Path::new(event["path"].as_str().unwrap())
                == std::path::Path::new("src/other.rs")
    }));
    assert_eq!(run(&["ls-files", "-s"]), before);
}

#[test]
fn cli_pod_exchange_across_two_host_stores_without_a_shared_checkout() {
    use sheprd_memory::pod::network::{Exchange, Network};
    use std::{io::Write, process::Stdio};
    let tmp = tempfile::tempdir().unwrap();
    let host = |name: &str, origin: &str, args: &[&str]| {
        let root = tmp.path().join(name);
        let state = root.join("state");
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            &["init", "-q", "-b", "main"],
            &["remote", "add", "origin", origin],
        ] {
            let result = sheprd_client::new_command("git")
                .current_dir(&root)
                .env("GIT_CONFIG_GLOBAL", root.join("empty"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(args)
                .status()
                .unwrap();
            assert!(result.success());
        }
        let checkout = Checkout::read(&root).unwrap();
        let db = sheprd_memory::path_in(&state.join("herdr/gpui"), &checkout.common_dir)
            .with_file_name("pod.sqlite3");
        let mut ledger = Ledger::open(&db).unwrap();
        let id = EndpointId::random();
        let key = |s: &str| {
            Uuid::new_v5(&Uuid::NAMESPACE_URL, s.as_bytes())
                .simple()
                .to_string()
        };
        let me = Member {
            host: None,
            chat: key(id.as_str()),
            branch: "main".into(),
            agent: "Codex".into(),
            worktree: key(checkout.git_dir.to_str().unwrap()),
        };
        ledger
            .record(
                &me,
                &Action::Active,
                &[(String::new(), None)],
                chrono::Utc::now().timestamp(),
            )
            .unwrap();
        let cmd = || {
            let mut c = sheprd_client::new_command(env!("CARGO_BIN_EXE_sheprd-acp"));
            c.env(AGENT_CHAT_ENV, id.as_str())
                .env("XDG_STATE_HOME", &state)
                .current_dir(&root)
                .arg("pod");
            c
        };
        let planned = cmd().args(args).output().unwrap();
        assert!(
            planned.status.success(),
            "{}",
            String::from_utf8_lossy(&planned.stderr)
        );
        (cmd(), cmd())
    };
    let (mut a, mut a_groups) = host("a", "git@github.com:org/project.git", &["plan", "net.rs"]);
    let (mut b, mut b_groups) = host(
        "b",
        "https://github.com/org/project",
        &["plan", "net.rs", "TIMEOUT"],
    );
    let send = |cmd: &mut std::process::Command, msg: Exchange| {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(&msg.encode().unwrap())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        Exchange::decode(&out.stdout).unwrap()
    };
    a.arg("exchange");
    b.arg("exchange");
    let Exchange::LocalV1(left) = send(&mut a, Exchange::PullV1) else {
        panic!()
    };
    let Exchange::LocalV1(right) = send(&mut b, Exchange::PullV1) else {
        panic!()
    };
    assert!(!left.is_empty() && !right.is_empty());
    let router = Network::at(&tmp.path().join("desktop/network.sqlite3"))
        .unwrap()
        .snapshot(chrono::Utc::now().timestamp())
        .unwrap();
    for (cmd, target, source) in [(&mut a, &left, &right), (&mut b, &right, &left)] {
        let delivery = router.for_host(target, std::iter::once(source));
        assert!(matches!(
            send(cmd, Exchange::DeliverV1(delivery)),
            Exchange::AckV1
        ));
    }
    let group = |cmd: &mut std::process::Command| {
        let out = cmd.args(["groups", "--json"]).output().unwrap();
        assert!(out.status.success());
        let groups: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0]["members"].as_array().unwrap().len(), 2);
        groups[0]["id"].clone()
    };
    assert_eq!(group(&mut a_groups), group(&mut b_groups));
}
