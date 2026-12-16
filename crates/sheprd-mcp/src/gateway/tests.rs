use super::*;
mod mobile;
mod presets;
#[cfg(unix)]
use crate::{Call, Handler};
#[cfg(unix)]
use serde_json::json;

fn remote() -> Record {
    Record::new(Server {
        name: "issues".into(),
        url: Some("https://example.org/mcp".into()),
        enabled: true,
        ..Server::default()
    })
}
#[test]
fn settings_are_atomic_and_enforce_unique_names() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().into());
    let original = remote();
    cfg.edit(|s| s.put(None, original.clone())).unwrap();
    assert!(matches!(
        cfg.edit(|s| s.put(None, remote())),
        Err(Error::Changed)
    ));
    assert_eq!(cfg.read().unwrap().find("issues").unwrap(), &original);
    for url in [
        "http://example.org",
        "https://user:secret@example.org",
        "https://example.org/?token=x",
        "file:///tmp/x",
    ] {
        let mut s = original.server.clone();
        s.url = Some(url.into());
        assert!(s.validate().is_err());
    }
    for name in ["a__b", "a_"] {
        let mut invalid = original.clone();
        invalid.server.name = name.into();
        assert!(matches!(
            cfg.edit(|s| s.put(None, invalid)),
            Err(Error::Invalid)
        ));
    }
}
#[test]
fn sync_orders_concurrent_edits_and_never_restores_stale_deletes() {
    let mut s = Settings {
        sync: true,
        member: "b".into(),
        ..Settings::default()
    };
    let mut r = remote();
    r.shared = true;
    r.writer = "a".into();
    r.home = "a".into();
    s.merge(vec![r.clone()]).unwrap();
    assert!(!s.trusted(&r));
    s.put(Some(&r), r.clone()).unwrap();
    let local = s.find("issues").unwrap().clone();
    assert!(s.trusted(&local));
    let mut concurrent = local.clone();
    concurrent.writer = "c".into();
    concurrent.server.url = Some("https://other.example/mcp".into());
    s.merge(vec![concurrent.clone(), local]).unwrap();
    assert_eq!(s.find("issues").unwrap(), &concurrent);
    assert!(!s.trusted(&concurrent));
    let mut deleted = concurrent.clone();
    deleted.deleted = true;
    deleted.version += 1;
    s.merge(vec![deleted, r, concurrent]).unwrap();
    assert!(s.active().next().is_none());
}
#[cfg(unix)]
#[test]
fn secret_is_bound_to_the_target_and_not_saved_in_settings() {
    use secrecy::SecretString;
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("private"));
    let mut r = remote();
    r.server.auth = Auth::Bearer;
    cfg.edit(|s| {
        s.allow_plaintext = true;
        s.put(None, r.clone())
    })
    .unwrap();
    cfg.save_secret(&r, SecretString::from("example-secret"))
        .unwrap();
    assert!(cfg.signed_in(&r).unwrap());
    assert!(
        !std::fs::read_to_string(cfg.path())
            .unwrap()
            .contains("example-secret")
    );
    let mut edited = r.clone();
    edited.server.url = Some("https://example.org/other".into());
    assert!(!cfg.signed_in(&edited).unwrap());
    cfg.forget(&r).unwrap();
    assert!(!cfg.signed_in(&r).unwrap());
}
#[cfg(unix)]
#[test]
fn stdio_session_is_shared_and_filtered_for_each_agent() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let script = r#"
 echo start >> starts
 read -r init
 echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
 read -r notification
 read -r list
 echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"hidden","inputSchema":{}},{"name":"search.issues","inputSchema":{"type":"object"}},{"name":"b__c","inputSchema":{}}]}}'
 for id in 3 4; do
     read -r call
     printf '%s\n' "$call" > call.json
     printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong"}]}}\n' "$id"
 done
 "#;
    let mut server = Server {
        name: "a".into(),
        enabled: true,
        command: Some("/bin/sh".into()),
        workspace: true,
        args: vec!["-c".into(), script.into()],
        ..Server::default()
    };
    server.tools.insert("search.issues".into());
    server.tools.insert("b__c".into());
    server.agents.insert("codex".into());
    cfg.edit(|s| s.put(None, Record::new(server))).unwrap();
    let host = Host::new(cfg.clone());
    let mut a = host.handler("codex".into(), root.path().into());
    let mut b = host.handler("codex".into(), root.path().into());
    let mut c = host.handler("other".into(), root.path().into());
    assert!(c.tools().is_empty());
    let tools = a.tools();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].name, "a__search.issues");
    assert_eq!(tools[1].name, "a__b__c");
    assert_eq!(b.tools().len(), 2);
    assert_eq!(
        std::fs::read_to_string(root.path().join("starts")).unwrap(),
        "start\n"
    );
    let call = |name: &str| Call {
        name: name.into(),
        arguments: Default::default(),
        client: None,
    };
    assert!(c.call(call("a__search.issues")).is_err());
    for (exposed, upstream) in [("a__search.issues", "search.issues"), ("a__b__c", "b__c")] {
        assert_eq!(
            a.call_value(call(exposed)).unwrap()["content"][0]["text"],
            json!("pong")
        );
        let forwarded: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.path().join("call.json")).unwrap()).unwrap();
        assert_eq!(forwarded["params"]["name"], upstream);
    }
    cfg.edit(|s| {
        s.servers[0].server.enabled = false;
        Ok(())
    })
    .unwrap();
    assert!(b.call(call("a__search.issues")).is_err());
}

#[cfg(unix)]
#[test]
fn only_temporary_access_tokens_cross_the_fleet_boundary() {
    use crate::client::SavedCredential;
    use chrono::Utc;
    use secrecy::{ExposeSecret, SecretString};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let root = tempfile::tempdir().unwrap();
    let home = Config::at(root.path().join("home"));
    let mut r = remote();
    r.server.auth = Auth::Oauth;
    r.shared = true;
    home.edit(|s| {
        s.allow_plaintext = true;
        s.fleet = "fleet".into();
        s.member = "home".into();
        s.sync = true;
        s.put(None, r)
    })
    .unwrap();
    let r = home.read().unwrap().find("issues").unwrap().clone();
    let credential = SavedCredential::OAuth {
        access_token: SecretString::from("short-access"),
        refresh_token: Some(SecretString::from("never-copy")),
        expires_at: Some(Utc::now() + chrono::Duration::minutes(20)),
        api_url: r.server.url.clone(),
        client_id: Some("private-client".into()),
        token_endpoint: Some("https://example.org/token".into()),
        tenant: None,
        email: None,
    };
    let (store, mut vault) = home.vault().unwrap();
    vault.insert(r.key().unwrap(), credential);
    home.persist(store, vault).unwrap();
    let grant = home.grant("fleet", &r.key().unwrap(), None).unwrap();
    let text = serde_json::to_string(&grant).unwrap();
    assert!(text.contains("short-access"));
    assert!(!text.contains("never-copy"));
    assert!(!text.contains("private-client"));
    assert!(home.grant("other", &r.key().unwrap(), None).is_err());
    struct Stub(Config, AtomicBool);
    impl Broker for Stub {
        fn current(&self, _: &str, _: &str) -> bool {
            self.1.load(Ordering::Relaxed)
        }
        fn fetch(
            &self,
            fleet: &str,
            _: &str,
            key: String,
            rejected: Option<TokenId>,
        ) -> Result<Grant> {
            self.0.grant(fleet, &key, rejected)
        }
    }
    let broker = Arc::new(Stub(home, AtomicBool::new(true)));
    let peer = Config::at(root.path().join("peer")).with_broker(broker.clone());
    peer.edit(|s| {
        s.member = "other".into();
        s.fleet = "fleet".into();
        s.sync = true;
        s.allow_plaintext = true;
        s.merge(vec![r.clone()])
    })
    .unwrap();
    assert!(peer.credential(&r, None).is_err());
    peer.edit(|s| s.put(Some(&r), r.clone())).unwrap();
    let r = peer.read().unwrap().find("issues").unwrap().clone();
    let cached = peer.credential(&r, None).unwrap().unwrap();
    assert_eq!(cached.bearer().expose_secret(), "short-access");
    assert!(matches!(
        cached,
        SavedCredential::OAuth {
            refresh_token: None,
            ..
        }
    ));
    broker.1.store(false, Ordering::Relaxed);
    assert!(matches!(peer.credential(&r, None), Err(Error::Home)));
    broker.1.store(true, Ordering::Relaxed);
    peer.forget(&r).unwrap();
    assert!(!peer.read().unwrap().trusted(&r));
    assert!(peer.credential(&r, None).is_err());
}

#[cfg(unix)]
#[test]
fn oauth_challenge_registration_rotation_and_401_retry() {
    exercise_browser_login(Login::Local);
}
#[cfg(unix)]
#[test]
fn sign_out_during_exchange_invalidates_the_browser_callback() {
    exercise_browser_login(Login::SignOut);
}
#[cfg(unix)]
#[test]
fn failed_credential_write_keeps_the_original_home_and_version() {
    exercise_browser_login(Login::Oversize);
}
#[cfg(unix)]
#[test]
fn successful_transfer_publishes_the_new_home_with_a_usable_credential() {
    exercise_browser_login(Login::Transfer);
}

#[cfg(unix)]
#[derive(Clone, Copy)]
enum Login {
    Local,
    SignOut,
    Oversize,
    Transfer,
}

#[cfg(unix)]
fn exercise_browser_login(case: Login) {
    use crate::client::SavedCredential;
    use secrecy::ExposeSecret;
    use std::{
        collections::HashMap,
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let endpoint = format!("{base}/mcp");
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("private"));
    let mut r = remote();
    r.server.url = Some(endpoint.clone());
    r.server.auth = Auth::Oauth;
    cfg.edit(|s| {
        s.allow_plaintext = true;
        if matches!(case, Login::Transfer | Login::Oversize) {
            r.shared = true;
            r.home = "original".into();
            s.member = "local".into();
            s.fleet = "fleet".into();
            s.sync = true;
        }
        s.put(None, r.clone())
    })
    .unwrap();
    let r = cfg.read().unwrap().find("issues").unwrap().clone();
    let other = cfg.clone();
    let server = thread::spawn(move || {
        let count = if matches!(case, Login::Local) { 12 } else { 5 };
        for i in 0..count {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(&conn);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut headers = HashMap::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                let (key, value) = line.split_once(':').unwrap();
                headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
            }
            let size = headers
                .get("content-length")
                .map_or(0, |s| s.parse::<usize>().unwrap());
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            let mut status = "200 OK";
            let mut extra = String::new();
            let value = match i {
                0 => {
                    assert!(first.starts_with("GET /mcp "));
                    status = "401 Unauthorized";
                    extra = format!(
                        "WWW-Authenticate: Bearer resource_metadata=\"{base}/protected\"\r\n"
                    );
                    json!({})
                }
                1 => {
                    assert!(first.starts_with("GET /protected "));
                    json!({"resource":format!("{base}/mcp"),"authorization_servers":[base],"scopes_supported":["read","offline_access"]})
                }
                2 => {
                    assert!(first.starts_with("GET /.well-known/oauth-authorization-server "));
                    json!({"issuer":base,"authorization_endpoint":format!("{base}/auth"),"registration_endpoint":format!("{base}/register"),"token_endpoint":format!("{base}/token")})
                }
                3 => {
                    assert!(first.starts_with("POST /register "));
                    let registration: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(registration["scope"], "read offline_access");
                    json!({"client_id":"fixture"})
                }
                4 | 9 => {
                    assert!(first.starts_with("POST /token "));
                    let form: HashMap<_, _> =
                        url::form_urlencoded::parse(&body).into_owned().collect();
                    assert_eq!(form["resource"], format!("{base}/mcp"));
                    if i == 4 {
                        assert!(form.contains_key("code_verifier"));
                        if matches!(case, Login::SignOut) {
                            let current = other.read().unwrap();
                            other.forget(current.find("issues").unwrap()).unwrap();
                        }
                        let refresh = if matches!(case, Login::Oversize) {
                            "x".repeat(70_000)
                        } else {
                            "first-refresh".to_owned()
                        };
                        json!({"access_token":"first-access","refresh_token":refresh,"expires_in":1200})
                    } else {
                        assert_eq!(form["refresh_token"], "first-refresh");
                        json!({"access_token":"second-access","refresh_token":"second-refresh","expires_in":1200})
                    }
                }
                _ => {
                    assert!(first.starts_with("POST /mcp "));
                    assert_eq!(
                        headers["authorization"],
                        if i >= 10 {
                            "Bearer second-access"
                        } else {
                            "Bearer first-access"
                        }
                    );
                    if i > 5 {
                        assert_eq!(headers["mcp-session-id"], "session");
                    }
                    let message: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    let result = match i {
                        5 => {
                            extra = "Mcp-Session-Id: session\r\n".into();
                            json!({"protocolVersion":"2025-06-18"})
                        }
                        6 => {
                            assert_eq!(message["method"], "notifications/initialized");
                            status = "202 Accepted";
                            json!({})
                        }
                        7 => json!({"tools":[{"name":"search","inputSchema":{"type":"object"}}]}),
                        8 => {
                            assert_eq!(message["method"], "tools/call");
                            status = "401 Unauthorized";
                            json!({})
                        }
                        11 => {
                            assert_eq!(message["method"], "tools/list");
                            json!({"tools":[{"name":"updated","inputSchema":{"type":"object"}}]})
                        }
                        _ => {
                            assert_eq!(message["params"]["name"], "search");
                            json!({"content":[{"type":"text","text":"done"}]})
                        }
                    };
                    json!({"jsonrpc":"2.0","id":message["id"],"result":result})
                }
            };
            let reply = value.to_string();
            write!(conn,"HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",reply.len()).unwrap();
        }
    });
    let pending = cfg.start_sign_in(&r).unwrap();
    let params: HashMap<_, _> = url::Url::parse(pending.authorize_url())
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(params["resource"], endpoint);
    assert_eq!(params["code_challenge_method"], "S256");
    let callback = format!(
        "{}?state={}&code=test",
        params["redirect_uri"], params["state"]
    );
    let browser = thread::spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        agent.get(callback).call().unwrap().status()
    });
    let start = Instant::now();
    let result = cfg.finish_sign_in(&r, pending, || start.elapsed() > Duration::from_secs(5));
    assert!(browser.join().unwrap().is_success());
    if !matches!(case, Login::Local) {
        server.join().unwrap();
        let settings = cfg.read().unwrap();
        let current = settings.find("issues").unwrap();
        if matches!(case, Login::Transfer) {
            result.unwrap();
            assert_eq!(current.home, "local");
            assert_eq!(current.version, r.version + 1);
            assert!(cfg.credential(current, None).unwrap().is_some());
        } else {
            assert!(matches!(
                (case, result),
                (Login::SignOut, Err(Error::Changed)) | (Login::Oversize, Err(Error::Limit))
            ));
            assert_eq!(current, &r);
            assert!(cfg.vault().unwrap().1.is_empty());
        }
        return;
    }
    result.unwrap();
    let host = Host::new(cfg.clone());
    let mut handler = host.handler("codex".into(), root.path().into());
    assert_eq!(handler.tools()[0].name, "issues__search");
    // A quiet HTTP server still gets a bounded refresh on reuse. Check
    // the deadline without sleeping or altering the machine's clock.
    let current = cfg.read().unwrap().find("issues").unwrap().clone();
    let directory = sheprd_client::local_path::home_dir().unwrap_or_else(|| cfg.directory.clone());
    host.with(&current, directory, |up| {
        let now = Instant::now();
        assert!(!up.refresh_due(now));
        assert!(up.refresh_due(now + Duration::from_secs(61)));
        Ok(())
    })
    .unwrap();
    let before = handler.tools_revision();
    let result = handler
        .call_value(Call {
            name: "issues__search".into(),
            arguments: Default::default(),
            client: None,
        })
        .unwrap();
    assert_eq!(result["content"][0]["text"], "done");
    assert_ne!(handler.tools_revision(), before);
    assert_eq!(handler.tools()[0].name, "issues__updated");
    assert_eq!(handler.tools()[0].name, "issues__updated");
    server.join().unwrap();
    let (_, vault) = cfg.vault().unwrap();
    assert!(
        matches!(&vault[&r.key().unwrap()],SavedCredential::OAuth{refresh_token:Some(t),..} if t.expose_secret()=="second-refresh")
    );
}

#[test]
fn secret_commands_require_a_native_absolute_executable_even_for_legacy_settings() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let mut r = Record::new(Server {
        name: "local".into(),
        workspace: true,
        enabled: true,
        secret_env: vec!["ACCESS".into()],
        ..Server::default()
    });
    for command in ["./tool", "../tool", "tool"] {
        r.server.command = Some(command.into());
        assert!(matches!(
            cfg.edit(|s| s.put(None, r.clone())),
            Err(Error::SecretCommand)
        ));
    }
    cfg.edit(|s| {
        s.allow_plaintext = true;
        s.servers.push(r.clone());
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        cfg.save_secret(&r, secrecy::SecretString::from(r#"{"ACCESS":"test"}"#)),
        Err(Error::SecretCommand)
    ));
    assert!(matches!(
        cfg.credential(&r, None),
        Err(Error::SecretCommand)
    ));
    r.server.command = Some(root.path().join("tool").to_string_lossy().into_owned());
    assert!(r.server.check_command().is_ok());
}

#[cfg(unix)]
#[test]
fn retargeting_and_fleet_removal_erase_secrets_without_touching_other_servers() {
    use secrecy::SecretString;
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let mut r = remote();
    r.server.auth = Auth::Bearer;
    let mut other = remote();
    other.server.name = "other".into();
    other.server.auth = Auth::Bearer;
    cfg.edit(|s| {
        s.allow_plaintext = true;
        s.sync = true;
        s.member = "home".into();
        s.put(None, r.clone())?;
        s.put(None, other.clone())
    })
    .unwrap();
    cfg.save_secret(&r, SecretString::from("original")).unwrap();
    cfg.save_secret(&other, SecretString::from("unrelated"))
        .unwrap();
    let put = |new: Record| {
        cfg.edit(|s| {
            let old = s.find("issues")?.clone();
            s.put(Some(&old), new)
        })
        .unwrap();
        cfg.read().unwrap().find("issues").unwrap().clone()
    };
    let mut changed = r.clone();
    changed.server.url = Some("https://example.org/new".into());
    put(changed);
    r = put(r);
    assert!(!cfg.signed_in(&r).unwrap());
    cfg.save_secret(&r, SecretString::from("replacement"))
        .unwrap();
    r.shared = true;
    r = put(r);
    assert!(cfg.signed_in(&r).unwrap());
    let mut tombstone = r.clone();
    tombstone.version += 1;
    tombstone.writer = "peer".into();
    tombstone.deleted = true;
    cfg.edit(|s| s.merge(vec![tombstone])).unwrap();
    let (_, vault) = cfg.vault().unwrap();
    assert_eq!(vault.len(), 1);
    assert!(vault.contains_key(&other.key().unwrap()));
    assert!(cfg.save_secret(&r, SecretString::from("stale")).is_err());
}
#[cfg(unix)]
#[test]
fn sign_out_stops_every_workspace_even_during_a_blocked_call() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let r = Record::new(Server {
        name: "local".into(),
        workspace: true,
        enabled: true,
        command: Some("/bin/sh".into()),
        secret_env: vec!["ACCESS".into()],
        args: vec![
            "-c".into(),
            r#"
        test "$ACCESS" = sample || exit 1
        echo $$ > pid
        read -r init
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
        read -r notification
        read -r list
        echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"wait","inputSchema":{}}]}}'
        read -r call
        echo waiting > waiting
        read -r blocked
        "#
            .into(),
        ],
        ..Server::default()
    });
    cfg.edit(|s| {
        s.allow_plaintext = true;
        s.put(None, r.clone())
    })
    .unwrap();
    cfg.save_secret(&r, secrecy::SecretString::from(r#"{"ACCESS":"sample"}"#))
        .unwrap();
    let host = Host::new(cfg.clone());
    let second = Host::new(Config::at(root.path().join("settings")));
    let other = root.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let mut idle = host.handler("codex".into(), root.path().into());
    let mut active = second.handler("codex".into(), other.clone());
    assert_eq!(idle.tools().len(), 1);
    assert_eq!(active.tools().len(), 1);
    let call = thread::spawn(move || {
        active.call_value(Call {
            name: "local__wait".into(),
            arguments: Default::default(),
            client: None,
        })
    });
    let start = Instant::now();
    while !other.join("waiting").exists() {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
    cfg.forget(&r).unwrap();
    for dir in [root.path(), &other] {
        let pid = std::fs::read_to_string(dir.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            rustix::process::test_kill_process(rustix::process::Pid::from_raw(pid).unwrap()),
            Err(rustix::io::Errno::SRCH)
        );
    }
    assert_eq!(call.join().unwrap().unwrap()["isError"], true);
    assert!(second.recent().unwrap().local.is_empty());
    assert!(host.recent().unwrap().local.is_empty());
    assert!(idle.tools().is_empty());
}

mod reliability;
