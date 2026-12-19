//! A phone answers an agent's secret request: listed, written once,
//! confined, told to the agent, and taken back.

use super::*;
use crate::hub::{ChatRow, Workspace};
use serde_json::{Value, json};
use sheprd_chat_protocol::{
    ClientMessage, Command, Cursor, EndpointId, Entry, EntryId, EntryKind, ServerMessage,
    Transcript, VERSION, read_frame, write_frame,
};
use sheprd_client::protocol::AgentStatus;
use std::{
    os::unix::{fs::PermissionsExt as _, net::UnixListener},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};

const VALUE: &str = "not-a-real-secret";

/// A computer whose one chat asks for what `asks` says.
struct Computer {
    dir: tempfile::TempDir,
    state: Shared,
    token: String,
    /// The prompts the chat was sent.
    prompts: mpsc::Receiver<String>,
}

impl Computer {
    async fn asking(asks: &[(&str, &str)]) -> Self {
        Self::losing(asks, Loses::Nothing).await
    }

    /// Whose chat loses its connection as `loses` says.
    async fn losing(asks: &[(&str, &str)], loses: Loses) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("app")).unwrap();
        let endpoint = EndpointId::random();
        let listener =
            UnixListener::bind(sheprd_chat_protocol::endpoint_path(dir.path(), &endpoint)).unwrap();
        let text = asks
            .iter()
            .map(|(key, dest)| format!(":::secret\nkey: {key}\ndest: {dest}\nRun the tests\n:::\n"))
            .collect();
        let (sent, prompts) = mpsc::channel();
        serve(listener, text, sent, loses);
        let layout = Layout {
            connected: true,
            boot: "b".into(),
            working: 0,
            workspaces: vec![Workspace {
                id: "w1".into(),
                label: "Work".into(),
                branch: None,
                cwd: dir.path().join("app").to_string_lossy().into_owned(),
                worktree: None,
                session: None,
                chats: vec![ChatRow {
                    pane: "p1".into(),
                    tab: "t1".into(),
                    endpoint,
                    agent: Some("claude".into()),
                    title: "Chat".into(),
                    named: true,
                    status: AgentStatus::Idle,
                }],
                terminals: Vec::new(),
            }],
        };
        let hub = Hub::offline_with_chats(layout, dir.path().to_path_buf());
        let state = state_with(dir.path(), hub);
        let (_, token) = signed_in(&state, 4);
        let computer = Self {
            dir,
            state,
            token,
            prompts,
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            while computer.requests().await.len() < asks.len() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        computer
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join("app").join(name)
    }

    async fn call(&self, request: HttpRequest<Body>) -> (StatusCode, String) {
        self.call_as(&self.token, request).await
    }

    async fn call_as(&self, token: &str, mut request: HttpRequest<Body>) -> (StatusCode, String) {
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let (status, _, body) = send(&self.state, request).await;
        assert!(!body.contains(VALUE), "{body}");
        (status, body)
    }

    async fn requests(&self) -> Vec<Value> {
        let (status, body) = self.call(get("/api/v2/vault/requests")).await;
        assert_eq!(status, StatusCode::OK);
        let body: Value = serde_json::from_str(&body).unwrap();
        body["requests"].as_array().unwrap().clone()
    }

    /// Delivers one item answering `request`, changed by `change`.
    async fn deliver(&self, request: &Value, change: impl FnOnce(&mut Value)) -> Value {
        let mut item = json!({
            "name": request["key"], "value": VALUE, "dest": request["dest"],
            "target": { "kind": "workspace", "workspace": "w1" }, "request": request["id"],
        });
        change(&mut item);
        let (status, body) = self
            .call(post("/api/v2/vault/deliver", json!({ "items": [item] })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        body["receipts"][0].clone()
    }

    async fn remove(&self, token: &str, dest: &str, generation: &Value) -> Value {
        self.remove_key(token, "API_KEY", dest, generation).await
    }

    async fn remove_key(&self, token: &str, key: &str, dest: &str, generation: &Value) -> Value {
        let item = json!({
            "name": key, "dest": dest, "generation": generation,
            "target": { "kind": "workspace", "workspace": "w1" },
        });
        let (status, body) = self
            .call_as(
                token,
                post("/api/v2/vault/remove", json!({ "items": [item] })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        body["receipts"][0]["status"].clone()
    }
}

/// When a chat's connection drops.
enum Loses {
    Nothing,
    /// At each of the first so many prompts, which it never takes.
    Prompts(usize),
    /// Once, after taking a prompt but before saying so. Back again, it is
    /// slow to send what was missed.
    Answer,
}

/// A chat program whose agent said `text`, reporting each prompt it takes.
fn serve(listener: UnixListener, text: String, prompts: mpsc::Sender<String>, mut loses: Loses) {
    std::thread::spawn(move || {
        let mut transcript = Transcript::new("Claude");
        transcript.entries = vec![Entry {
            id: EntryId(1),
            kind: EntryKind::Agent { text },
        }];
        let epoch = uuid::Uuid::new_v4();
        let mut slow = false;
        while let Ok((stream, _)) = listener.accept() {
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            let _: Option<ClientMessage> = read_frame(&mut reader).unwrap();
            for message in [
                ServerMessage::Welcome {
                    agent: "Claude".into(),
                    pane: Some("p1".into()),
                    version: VERSION,
                },
                ServerMessage::Snapshot {
                    cursor: Cursor { epoch, seq: 0 },
                    transcript: Box::new(transcript.clone()),
                },
            ] {
                write_frame(&mut writer, &message).unwrap();
                if slow {
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
            while let Ok(Some(message)) = read_frame::<_, ClientMessage>(&mut reader) {
                if let ClientMessage::Command { command, id } = message {
                    if let Command::Prompt { text, .. } = command {
                        if let Loses::Prompts(left @ 1..) = &mut loses {
                            *left -= 1;
                            break;
                        }
                        transcript.entries.push(Entry {
                            id: EntryId(2),
                            kind: EntryKind::User {
                                guest: None,
                                text: text.clone(),
                                files: 0,
                                note: None,
                            },
                        });
                        let _ = prompts.send(text);
                        if matches!(loses, Loses::Answer) {
                            loses = Loses::Nothing;
                            slow = true;
                            break;
                        }
                    }
                    let _ = write_frame(&mut writer, &ServerMessage::Ack { id, rejected: None });
                }
            }
        }
    });
}

#[tokio::test]
async fn a_request_is_written_once_and_its_agent_told() {
    let computer = Computer::asking(&[("API_KEY", "env-file:.env.local")]).await;
    let request = computer.requests().await.remove(0);
    assert_eq!(request["pane"], "p1");
    assert_eq!(request["workspace"], "w1");
    assert_eq!(request["computer"], "Studio");
    assert_eq!(request["reason"], "Run the tests");
    assert_eq!(request["source"], "chat");
    assert!(request["created"].as_u64().unwrap() > 0);

    let receipt = computer.deliver(&request, |_| {}).await;
    assert_eq!(receipt["status"], "written");
    assert_eq!(receipt["generation"], 1);
    let file = computer.file(".env.local");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        format!("API_KEY={VALUE}\n")
    );
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);

    // The agent gets the receipt, which names no value.
    let state = computer.state.clone();
    let prompts = computer.prompts;
    let told = tokio::task::spawn_blocking(move || prompts.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(told, receipt["summary"]);
    assert!(told.starts_with("Injected API_KEY (17 bytes) into .env.local"));

    // Answered everywhere, before the transcript even shows the receipt.
    let auth = format!("Bearer {}", computer.token);
    let mut again = get("/api/v2/vault/requests");
    again
        .headers_mut()
        .insert(header::AUTHORIZATION, HeaderValue::from_str(&auth).unwrap());
    assert_eq!(send(&state, again).await.2, r#"{"requests":[]}"#);

    // Neither record holds the value.
    for name in ["held.json", "audit.jsonl"] {
        let path = computer.dir.path().join("vault").join(name);
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(
            saved.contains("API_KEY") && !saved.contains(VALUE),
            "{saved}"
        );
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

/// Offers `id` as Sheprd does for `sheprd modal secret` run in `p1`, or
/// in a chat this computer does not have.
fn offer(computer: &Computer, id: &str, here: bool, taking: Option<&str>) -> Vec<String> {
    let layout = computer.state.hub.layout();
    let request = crate::control::vault::CommandRequest {
        id: id.into(),
        endpoint: if here {
            layout.workspaces[0].chats[0].endpoint.clone()
        } else {
            EndpointId::random()
        },
        key: "API_KEY".into(),
        dest: "env-file:.env.local".into(),
        title: "Provide API_KEY".into(),
        reason: "Run the tests".into(),
    };
    let (stop, _) = tokio::sync::watch::channel(false);
    let answer = crate::server::answer_for_tests(
        &computer.state,
        &stop,
        crate::control::Request::SecretRequests(crate::control::vault::Offer {
            requests: vec![request],
            taking: taking.map(str::to_owned),
        }),
    );
    let crate::control::Response::SecretRequests { answered } = answer else {
        panic!("{answer:?}");
    };
    answered.into_iter().map(|one| one.summary).collect()
}

#[tokio::test]
async fn a_commands_request_is_answered_like_a_chats() {
    // A block for another key shows the chat is connected.
    let computer = Computer::asking(&[("OTHER", "file:other")]).await;
    assert!(offer(&computer, "elsewhere", false, None).is_empty());
    assert_eq!(computer.requests().await.len(), 1);

    assert!(offer(&computer, "cmd-1", true, None).is_empty());
    let (_, home) = computer.call(get("/api/v2/home")).await;
    let home: Value = serde_json::from_str(&home).unwrap();
    assert_eq!(home["secrets"][0]["id"], "cmd-1");
    assert_eq!(home["secrets"][0]["pane"], "p1");
    let request = computer.requests().await.remove(1);
    assert_eq!(request["source"], "command");
    assert_eq!(request["workspace"], "w1");
    assert!(request["worktree"].as_str().unwrap().ends_with("/app"));

    let receipt = computer.deliver(&request, |_| {}).await;
    assert_eq!(receipt["status"], "written");
    assert_eq!(
        std::fs::read_to_string(computer.file(".env.local")).unwrap(),
        format!("API_KEY={VALUE}\n")
    );
    // Sheprd hears of it, and nothing offers it again.
    let summary = receipt["summary"].as_str().unwrap();
    assert_eq!(offer(&computer, "cmd-1", true, None), [summary]);
    assert_eq!(computer.requests().await.len(), 1);
    let again = computer.deliver(&request, |_| {}).await;
    assert_eq!(again["reason"], "unknown_request");
    let (_, home) = computer.call(get("/api/v2/home")).await;
    assert!(!home.contains("cmd-1"));

    let prompts = computer.prompts;
    let told = tokio::task::spawn_blocking(move || prompts.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(told, summary);
}

#[tokio::test]
async fn a_commands_receipt_that_arrived_is_not_sent_twice() {
    let computer = Computer::losing(&[("OTHER", "file:other")], Loses::Answer).await;
    offer(&computer, "cmd-1", true, None);
    let request = computer.requests().await.remove(1);
    let receipt = computer.deliver(&request, |_| {}).await;
    let prompts = computer.prompts;
    let (told, more) = tokio::task::spawn_blocking(move || {
        (
            prompts.recv_timeout(Duration::from_secs(5)).unwrap(),
            prompts.recv_timeout(Duration::from_secs(2)).is_ok(),
        )
    })
    .await
    .unwrap();
    assert_eq!(told, receipt["summary"]);
    assert!(!more);
}

#[tokio::test]
async fn a_request_taken_on_the_desktop_is_refused_to_phones() {
    let computer = Computer::asking(&[("OTHER", "file:other")]).await;
    offer(&computer, "cmd-1", true, None);
    let request = computer.requests().await.remove(1);
    assert!(offer(&computer, "cmd-1", true, Some("cmd-1")).is_empty());
    let late = computer.deliver(&request, |_| {}).await;
    assert_eq!(late["reason"], "unknown_request");
    assert!(!computer.file(".env.local").exists());
}

#[tokio::test]
async fn a_second_answer_is_refused_and_changes_nothing() {
    let computer = Computer::asking(&[("API_KEY", "file:key")]).await;
    let request = computer.requests().await.remove(0);
    assert_eq!(
        computer.deliver(&request, |_| {}).await["status"],
        "written"
    );
    let second = computer
        .deliver(&request, |item| item["value"] = json!("another"))
        .await;
    assert_eq!(second["reason"], "unknown_request");
    assert_eq!(
        std::fs::read_to_string(computer.file("key")).unwrap(),
        VALUE
    );
}

#[tokio::test]
async fn a_delivery_must_match_what_was_asked() {
    let computer = Computer::asking(&[("API_KEY", "env-file:.env.local")]).await;
    let request = computer.requests().await.remove(0);
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 7] = [
        ("unknown_request", |item| item["request"] = json!("rq-0")),
        ("unknown_request", |item| item["request"] = Value::Null),
        ("request_mismatch", |item| item["name"] = json!("OTHER")),
        ("request_mismatch", |item| {
            item["dest"] = json!("env-file:.env")
        }),
        ("request_mismatch", |item| {
            item["target"] = json!({ "kind": "computer" })
        }),
        ("outside_root", |item| {
            item["dest"] = json!("env-file:../up")
        }),
        ("too_large", |item| {
            item["value"] = json!("x".repeat(65 * 1024))
        }),
    ];
    for (reason, change) in cases {
        let receipt = computer.deliver(&request, change).await;
        assert_eq!(receipt["status"], "refused", "{reason}");
        assert_eq!(receipt["reason"], reason);
    }
    assert!(!computer.file(".env.local").exists() && !computer.file(".env").exists());
    // Still waiting for a right one.
    assert_eq!(computer.requests().await.len(), 1);
}

#[tokio::test]
async fn links_and_workspace_env_are_refused() {
    let computer = Computer::asking(&[("API_KEY", "file:linked/key"), ("API_KEY", "env")]).await;
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), computer.file("linked")).unwrap();
    let requests = computer.requests().await;
    let linked = computer.deliver(&requests[0], |_| {}).await;
    assert_eq!(linked["reason"], "outside_root");
    assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    let env = computer.deliver(&requests[1], |_| {}).await;
    assert_eq!(env["reason"], "invalid_destination");
    // The phone derives the target from the absence of a workspace.
    assert!(requests[1].get("workspace").is_none());
    let written = computer
        .deliver(&requests[1], |item| {
            item["target"] = json!({ "kind": "computer" });
        })
        .await;
    assert_eq!(written["status"], "written");
    assert!(sheprd_credentials::writer::is_receipt_for(
        written["summary"].as_str().unwrap(),
        "API_KEY",
        &sheprd_credentials::writer::Destination::Env
    ));
    assert_eq!(computer.requests().await.len(), 1);
    let again = computer
        .deliver(&requests[1], |item| {
            item["target"] = json!({ "kind": "computer" });
        })
        .await;
    assert_eq!(again["reason"], "unknown_request");
}

#[tokio::test]
async fn a_file_git_would_commit_needs_write_anyway() {
    let computer = Computer::asking(&[("API_KEY", "env-file:.env")]).await;
    let init = sheprd_client::new_command("git")
        .args(["init", "-q"])
        .arg(computer.file(""))
        .status()
        .unwrap();
    assert!(init.success());
    let request = computer.requests().await.remove(0);
    let refused = computer.deliver(&request, |_| {}).await;
    assert_eq!(refused["reason"], "not_ignored");
    assert!(!computer.file(".env").exists());
    let written = computer
        .deliver(&request, |item| item["allow_tracked"] = json!(true))
        .await;
    assert_eq!(written["status"], "written");
}

#[tokio::test]
async fn conditional_delivery_cannot_overwrite_another_phones_newer_value() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, first) = signed_in(&state, 4);
    let (_, second) = signed_in(&state, 5);
    let write = async |token: &str, value: &str, expected: Option<u64>| {
        let mut item = json!({
            "name": "API_KEY", "value": value, "dest": "env", "target": { "kind": "computer" }
        });
        if let Some(generation) = expected {
            item["expected_generation"] = json!(generation);
        }
        let mut request = post("/api/v2/vault/deliver", json!({ "items": [item] }));
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let (status, _, body) = send(&state, request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!body.contains(value));
        serde_json::from_str::<Value>(&body).unwrap()["receipts"][0].clone()
    };
    let initial = write(&first, VALUE, None).await;
    let old = initial["generation"].as_u64().unwrap();
    let replacement = write(&second, "newer-value", Some(old)).await;
    assert_eq!(replacement["status"], "written");
    assert!(replacement["generation"].as_u64().unwrap() > old);
    let stale = write(&first, "stale-value", Some(old)).await;
    assert_eq!(stale["status"], "refused");
    assert_eq!(stale["reason"], "superseded");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("vault/env")).unwrap(),
        "API_KEY=newer-value\n"
    );
}

#[tokio::test]
async fn only_the_phone_that_wrote_takes_back_its_latest_write() {
    let dest = "env-file:.env.local";
    let computer = Computer::asking(&[("API_KEY", dest)]).await;
    std::fs::write(computer.file(".env.local"), "MINE=1\n").unwrap();
    let request = computer.requests().await.remove(0);
    let generation = computer.deliver(&request, |_| {}).await["generation"].clone();
    let (_, other) = signed_in(&computer.state, 5);

    let (_, held) = computer.call(get("/api/v2/vault/held")).await;
    let held: Value = serde_json::from_str(&held).unwrap();
    assert_eq!(held["held"][0]["dest"], dest);
    assert_eq!(held["held"][0]["generation"], generation);
    let (_, theirs) = computer.call_as(&other, get("/api/v2/vault/held")).await;
    assert_eq!(theirs, r#"{"held":[]}"#);

    let token = computer.token.clone();
    assert_eq!(computer.remove(&other, dest, &generation).await, "absent");
    assert_eq!(computer.remove(&token, dest, &json!(0)).await, "superseded");
    assert_eq!(computer.remove(&token, dest, &generation).await, "removed");
    assert_eq!(
        std::fs::read_to_string(computer.file(".env.local")).unwrap(),
        "MINE=1\n"
    );
    assert_eq!(computer.remove(&token, dest, &generation).await, "absent");
}

#[tokio::test]
async fn an_older_key_taken_back_leaves_a_newer_one_in_the_same_file() {
    let computer = Computer::asking(&[("OLD", "file:key"), ("NEW", "file:key")]).await;
    let requests = computer.requests().await;
    let old = computer.deliver(&requests[0], |_| {}).await;
    let new = computer
        .deliver(&requests[1], |item| item["value"] = json!("newer"))
        .await;
    let token = computer.token.clone();
    let remove = async |key, receipt: &Value| {
        computer
            .remove_key(&token, key, "file:key", &receipt["generation"])
            .await
    };
    assert_eq!(remove("OLD", &old).await, "superseded");
    assert_eq!(
        std::fs::read_to_string(computer.file("key")).unwrap(),
        "newer"
    );
    assert_eq!(remove("NEW", &new).await, "removed");
    assert!(!computer.file("key").exists());
}

#[tokio::test]
async fn a_receipt_lost_with_the_connection_is_sent_again() {
    let computer = Computer::losing(&[("API_KEY", "file:key")], Loses::Prompts(2)).await;
    let request = computer.requests().await.remove(0);
    let receipt = computer.deliver(&request, |_| {}).await;
    assert_eq!(receipt["status"], "written");
    let prompts = computer.prompts;
    let (told, more) = tokio::task::spawn_blocking(move || {
        let told = prompts.recv_timeout(Duration::from_secs(30)).unwrap();
        (
            told,
            prompts.recv_timeout(Duration::from_millis(200)).is_ok(),
        )
    })
    .await
    .unwrap();
    assert_eq!(told, receipt["summary"]);
    assert!(!more, "the receipt came twice");
}

#[tokio::test]
async fn a_receipt_taken_just_before_the_connection_drops_is_not_repeated() {
    let computer = Computer::losing(&[("API_KEY", "file:key")], Loses::Answer).await;
    let request = computer.requests().await.remove(0);
    let receipt = computer.deliver(&request, |_| {}).await;
    let prompts = computer.prompts;
    // Long enough to reconnect, catch up, and wrongly send it again.
    let (told, more) = tokio::task::spawn_blocking(move || {
        let told = prompts.recv_timeout(Duration::from_secs(30)).unwrap();
        (told, prompts.recv_timeout(Duration::from_secs(3)).is_ok())
    })
    .await
    .unwrap();
    assert_eq!(told, receipt["summary"]);
    assert!(!more, "the receipt came twice");
}

#[tokio::test]
async fn malformed_bodies_are_refused_without_quoting_them() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let (_, token) = signed_in(&state, 4);
    for path in ["/api/v2/vault/requests", "/api/v2/vault/held"] {
        assert_eq!(send(&state, get(path)).await.0, StatusCode::UNAUTHORIZED);
    }
    let item = json!({
        "name": "K", "value": "v", "dest": "env", "target": { "kind": "computer" }
    });
    for (path, body) in [
        ("/api/v2/vault/deliver", json!({ "items": [] })),
        ("/api/v2/vault/deliver", json!({ "items": vec![item; 17] })),
        ("/api/v2/vault/deliver", json!({ "items": VALUE })),
        ("/api/v2/vault/remove", json!({ "items": [] })),
    ] {
        assert_eq!(
            send(&state, post(path, body.clone())).await.0,
            StatusCode::UNAUTHORIZED
        );
        let mut request = post(path, body);
        request.headers_mut().insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        let (status, _, answer) = send(&state, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert!(!answer.contains(VALUE), "{answer}");
    }
}
