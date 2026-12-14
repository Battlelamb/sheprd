use super::*;
#[cfg(unix)]
use std::{
    thread,
    time::{Duration, Instant},
};

fn shared(name: &str) -> Record {
    let mut r = remote();
    r.server.name = name.into();
    r.shared = true;
    r.home = "peer".into();
    r.writer = "peer".into();
    r
}
fn settings() -> Settings {
    Settings {
        sync: true,
        member: "local".into(),
        fleet: "fleet".into(),
        ..Default::default()
    }
}

#[test]
fn conflicting_name_cannot_block_an_unrelated_removal_or_addition() {
    let mut original = settings();
    let local = remote();
    original.put(None, local.clone()).unwrap();
    let mut removed = shared("removed");
    original.merge(vec![removed.clone()]).unwrap();
    removed.deleted = true;
    removed.version += 1;
    let conflict = shared("issues");
    let added = shared("added");
    let mut replacement = shared("removed");
    replacement.server.url = Some("https://other.example/mcp".into());
    let mut batch = vec![
        conflict.clone(),
        replacement.clone(),
        added.clone(),
        removed.clone(),
    ];
    for _ in 0..2 {
        let mut s = original.clone();
        s.merge(batch.clone()).unwrap();
        assert_eq!(s.find("issues").unwrap(), &local);
        assert_eq!(s.find("added").unwrap(), &added);
        assert_eq!(s.find("removed").unwrap(), &replacement);
        assert!(s.servers.contains(&removed));
        assert!(!s.trusted(&replacement));
        let mut renamed = local.clone();
        renamed.server.name = "personal".into();
        s.put(Some(&local), renamed).unwrap();
        s.merge(batch.clone()).unwrap();
        assert_eq!(s.find("issues").unwrap(), &conflict);
        assert!(!s.trusted(&conflict));
        batch.reverse();
    }
}

#[test]
fn paused_sync_allows_revocation_without_approving_a_new_target() {
    let mut s = settings();
    let original = shared("issues");
    s.merge(vec![original.clone()]).unwrap();
    let mut peer = s.clone();
    s.sync = false;
    let mut off = original.clone();
    off.server.enabled = false;
    let mut changed = off.clone();
    changed.server.url = Some("https://different.example/mcp".into());
    assert!(s.put(Some(&original), changed).is_err());
    assert!(s.put(None, shared("new")).is_err());
    s.put(Some(&original), off).unwrap();
    let disabled = s.find("issues").unwrap().clone();
    assert!(!disabled.server.enabled && !s.trusted(&disabled));
    assert_eq!(disabled.writer, "local");
    assert_eq!(disabled.version, original.version + 1);
    let mut on = disabled.clone();
    on.server.enabled = true;
    assert!(s.put(Some(&disabled), on).is_err());
    peer.merge(s.servers.clone()).unwrap();
    assert!(!peer.find("issues").unwrap().server.enabled);
    let mut deleted = disabled.clone();
    deleted.deleted = true;
    s.put(Some(&disabled), deleted).unwrap();
    assert!(s.active().next().is_none());
    assert!(!s.sync);
    s.sync = true;
    s.merge(vec![original]).unwrap();
    peer.merge(s.servers).unwrap();
    assert!(peer.active().next().is_none());
}

#[cfg(unix)]
#[test]
fn simultaneous_peer_rejections_spend_only_one_refresh_token() {
    concurrent_renewal(false);
}

#[cfg(unix)]
#[test]
fn signing_out_during_peer_renewal_cannot_restore_the_grant() {
    concurrent_renewal(true);
}

#[cfg(unix)]
fn concurrent_renewal(sign_out: bool) {
    use crate::client::SavedCredential;
    use chrono::Utc;
    use secrecy::SecretString;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        sync::{Arc, Barrier},
    };
    let root = tempfile::tempdir().unwrap();
    let home = Config::at(root.path().join("home"));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut r = shared("issues");
    r.home = "local".into();
    r.server.auth = Auth::Oauth;
    r.server.url = Some(format!("{url}/mcp"));
    home.edit(|s| {
        *s = settings();
        s.allow_plaintext = true;
        s.put(None, r.clone())
    })
    .unwrap();
    let old = SavedCredential::OAuth {
        access_token: SecretString::from("old-access"),
        refresh_token: Some(SecretString::from("old-refresh")),
        expires_at: Some(Utc::now() + chrono::Duration::minutes(20)),
        client_id: Some("client".into()),
        token_endpoint: Some(format!("{url}/token")),
        tenant: None,
        email: None,
        api_url: r.server.url.clone(),
    };
    let rejected = TokenId::of(&old);
    assert!(
        !serde_json::to_string(&rejected)
            .unwrap()
            .contains("old-access")
    );
    let key = r.key().unwrap();
    let (store, mut vault) = home.vault().unwrap();
    vault.insert(key.clone(), old);
    home.persist(store, vault).unwrap();
    let ready = Arc::new(Barrier::new(3));
    let requests = [0, 1].map(|_| {
        let (ready, home, key) = (ready.clone(), home.clone(), key.clone());
        thread::spawn(move || {
            ready.wait();
            home.grant("fleet", &key, Some(rejected))
        })
    });
    listener.set_nonblocking(true).unwrap();
    ready.wait();
    let start = Instant::now();
    let mut conn = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        assert!(start.elapsed() < Duration::from_secs(4));
        thread::sleep(Duration::from_millis(10));
    };
    // A second HTTP request would fail instead of silently rotating twice.
    drop(listener);
    // macOS can inherit the listener's nonblocking mode on accept.
    conn.set_nonblocking(false).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(&conn);
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line.trim().is_empty() {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    assert!(
        url::form_urlencoded::parse(&body)
            .any(|(key, value)| key == "refresh_token" && value == "old-refresh")
    );
    // An independent fallback process opens this same file. The gateway
    // must keep its lock even while mcp.lock is free for sign-out.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(home.directory.join(format!("mcp-{}-refresh.lock", r.id)))
        .unwrap();
    assert!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    if sign_out {
        let record = home.read().unwrap().find("issues").unwrap().clone();
        home.forget(&record).unwrap();
    }
    // The new grant is valid but already inside the proactive refresh window.
    let reply = r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":45}"#;
    write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{reply}",reply.len()).unwrap();
    if sign_out {
        for request in requests {
            assert!(request.join().unwrap().is_err());
        }
        assert!(home.vault().unwrap().1.is_empty());
        lock.try_lock().unwrap();
        return;
    }
    for request in requests {
        let grant = request.join().unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(grant).unwrap()["access_token"],
            "new-access"
        );
    }
    lock.try_lock().unwrap();
    drop(lock);
    let stale = home.grant("fleet", &key, Some(rejected)).unwrap();
    assert_eq!(
        serde_json::to_value(stale).unwrap()["access_token"],
        "new-access"
    );
}

#[cfg(unix)]
#[test]
fn delayed_discovery_returns_ready_tools_then_notifies_and_preserves_order() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    cfg.edit(|s| {
        s.put(None, server("slow"))?;
        let mut broken = server("broken");
        broken.server.command = Some(root.path().join("missing").to_string_lossy().into_owned());
        s.put(None, broken)?;
        s.put(None, server("fast"))
    })
    .unwrap();
    let host = Host::new(cfg);
    let mut a = host.handler("codex".into(), root.path().into());
    let mut b = host.handler("claude".into(), root.path().into());
    let first = a.tools_revision();
    let start = Instant::now();
    let other = thread::spawn(move || {
        let tools = b.tools();
        (b, tools)
    });
    let early = a.tools();
    let (b, second) = other.join().unwrap();
    std::fs::write(root.path().join("release"), "").unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    for list in [early, second] {
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "fast__ping");
    }
    let start = Instant::now();
    while a.tools_revision() == first || b.tools_revision() == first {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        a.tools()
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["slow__ping", "fast__ping"]
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("starts")).unwrap(),
        "start\n"
    );
}

#[cfg(unix)]
pub(super) fn server(name: &str) -> Record {
    Record::new(Server {
        name: name.into(),
        enabled: true,
        workspace: true,
        command: Some("/bin/sh".into()),
        args: vec![
            "-c".into(),
            r#"
        read -r init
        if [ "$0" = slow ]; then
            echo start >> starts
            while [ ! -f release ]; do sleep 0.05; done
        fi
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
        read -r notification
        read -r list
        echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"ping","inputSchema":{}}]}}'
        read -r done
        "#
            .into(),
            name.into(),
        ],
        ..Server::default()
    })
}

#[cfg(unix)]
#[test]
fn failed_workspace_launches_do_not_consume_the_session_pool() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let mut bad = server("broken");
    bad.server.command = Some(root.path().join("missing").to_string_lossy().into_owned());
    let good = server("fast");
    cfg.edit(|s| {
        s.put(None, bad.clone())?;
        s.put(None, good.clone())
    })
    .unwrap();
    let host = Host::new(cfg);
    for i in 0..64 {
        let cwd = root.path().join(i.to_string());
        std::fs::create_dir(&cwd).unwrap();
        assert!(host.with(&bad, cwd, |_| Ok(())).is_err());
    }
    assert_eq!(
        host.with(&good, root.path().into(), |up| Ok(up.tools.len()))
            .unwrap(),
        1
    );
}

#[test]
fn local_approval_cannot_overwrite_a_concurrent_deletion() {
    let mut a = settings();
    a.member = "a".into();
    let mut b = settings();
    b.member = "b".into();
    a.put(None, shared("issues")).unwrap();
    b.merge(a.servers.clone()).unwrap();
    let old = a.servers[0].clone();
    let mut deleted = old.clone();
    deleted.deleted = true;
    a.put(Some(&old), deleted).unwrap();
    b.put(Some(&old), old.clone()).unwrap();
    assert!(b.trusted(&old));
    assert_eq!(b.servers[0], old);
    a.merge(b.servers.clone()).unwrap();
    b.merge(a.servers.clone()).unwrap();
    for s in [a, b] {
        assert_eq!(s.active().count(), 0);
        assert!(!s.trusted(&old));
    }
}

#[test]
fn rebinding_never_exports_or_approves_previous_fleet_records() {
    for (fleet, member) in [("new", "local"), ("fleet", "rejoined")] {
        let mut s = settings();
        let mut removed = shared("removed");
        removed.deleted = true;
        let imported = shared("unapproved");
        let trusted = shared("approved");
        s.merge(vec![removed, imported.clone(), trusted.clone()])
            .unwrap();
        s.put(Some(&trusted), trusted.clone()).unwrap();
        s.put(None, remote()).unwrap();
        let previous = s.clone();
        s.bind_fleet("fleet".into(), "local".into()).unwrap();
        assert_eq!(s, previous);
        s.bind_fleet(fleet.into(), member.into()).unwrap();
        assert!(s.sync && s.fleet == fleet && s.member == member);
        assert!(
            s.servers
                .iter()
                .all(|r| !r.shared && !r.deleted && r.home.is_empty() && r.writer.is_empty())
        );
        assert!(s.trusted(s.find("approved").unwrap()));
        assert!(s.trusted(s.find("issues").unwrap()));
        let detached = s.find("unapproved").unwrap().clone();
        assert!(!s.trusted(&detached));
        assert!(s.put(Some(&imported), imported.clone()).is_err());
        s.put(Some(&detached), detached.clone()).unwrap();
        assert!(s.trusted(s.find("unapproved").unwrap()));
        let old = s.find("approved").unwrap().clone();
        let mut export = old.clone();
        export.shared = true;
        s.put(Some(&old), export).unwrap();
        assert_eq!(s.find("approved").unwrap().home, member);
    }
}

#[cfg(unix)]
#[test]
fn changing_fleets_keeps_own_credentials_and_discards_borrowed_grants() {
    use crate::client::SavedCredential;
    use secrecy::SecretString;
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::at(dir.path().join("settings"));
    let mut own = shared("own");
    own.home = "local".into();
    own.server.auth = Auth::Oauth;
    let mut borrowed = shared("borrowed");
    borrowed.server.auth = Auth::Oauth;
    cfg.edit(|s| {
        *s = settings();
        s.allow_plaintext = true;
        s.put(None, own.clone())?;
        s.put(None, borrowed.clone())?;
        s.merge(vec![shared("unknown")])
    })
    .unwrap();
    let (store, mut vault) = cfg.vault().unwrap();
    let credential = SavedCredential::OAuth {
        access_token: SecretString::from("access"),
        refresh_token: None,
        expires_at: Some(chrono::Utc::now() + chrono::Duration::minutes(20)),
        client_id: None,
        token_endpoint: None,
        tenant: None,
        email: None,
        api_url: own.server.url.clone(),
    };
    vault.insert(own.key().unwrap(), credential.clone());
    vault.insert(
        format!("{}-fleet-peer", borrowed.key().unwrap()),
        credential,
    );
    cfg.persist(store, vault).unwrap();
    assert!(cfg.signed_in(&borrowed).unwrap());
    cfg.edit(|s| s.bind_fleet("new".into(), "new-member".into()))
        .unwrap();
    let current = cfg.read().unwrap();
    assert!(!current.trusted(current.find("unknown").unwrap()));
    assert!(!cfg.signed_in(current.find("borrowed").unwrap()).unwrap());
    assert!(cfg.signed_in(current.find("own").unwrap()).unwrap());
    assert_eq!(cfg.vault().unwrap().1.len(), 1);
    assert!(cfg.grant("new", &own.key().unwrap(), None).is_err());
}

#[test]
fn rejected_rename_preserves_approval_until_a_replacement_is_accepted() {
    let mut s = settings();
    let r = shared("approved");
    s.merge(vec![r.clone()]).unwrap();
    s.put(Some(&r), r.clone()).unwrap();
    s.put(None, remote()).unwrap();
    let mut next = r.clone();
    next.version += 1;
    next.server.name = "issues".into();
    for _ in 0..2 {
        s.merge(vec![next.clone()]).unwrap();
        assert_eq!(s.find("approved").unwrap(), &r);
        assert!(s.trusted(&r));
    }
    next.server.name = "accepted".into();
    s.merge(vec![next.clone()]).unwrap();
    assert_eq!(s.find("accepted").unwrap(), &next);
    assert!(!s.trusted(&next));
}

#[test]
fn tool_names_have_their_own_limits_with_and_without_an_allowlist() {
    let mut s = remote().server;
    for allowed in ["search.issues", &"x".repeat(128)] {
        assert!(s.permits(allowed));
        s.tools.insert(allowed.to_string());
        s.validate().unwrap();
        assert!(s.permits(allowed));
        assert!(!s.permits("other"));
        s.tools.clear();
    }
    for invalid in ["", "two words", "new\nline", &"x".repeat(129)] {
        assert!(!s.permits(invalid));
        s.tools.insert(invalid.to_string());
        assert!(s.validate().is_err());
        s.tools.clear();
    }
    s.agents.insert("search.issues".into());
    assert!(s.validate().is_err());
}

#[cfg(unix)]
#[test]
fn changing_process_sharing_reclaims_idle_slots_in_both_cleanup_paths() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("config"));
    let r = server("fixture");
    cfg.edit(|s| s.put(None, r.clone())).unwrap();
    let host = Host::new(cfg.clone());
    let mut first = host.handler("codex".into(), root.path().into());
    let mut second = host.handler("claude".into(), root.path().into());
    assert_eq!(first.tools().len(), 1);
    assert_eq!(second.tools().len(), 1);
    assert_eq!(host.session_count().unwrap(), 1);
    cfg.edit(|s| {
        s.policies.entry(r.id).or_default().separate = true;
        Ok(())
    })
    .unwrap();
    assert_eq!(first.tools().len(), 1);
    assert_eq!(second.tools().len(), 1);
    assert_eq!(host.session_count().unwrap(), 2);
    cfg.edit(|s| {
        s.policies.remove(&r.id);
        Ok(())
    })
    .unwrap();
    host.prune();
    assert_eq!(host.session_count().unwrap(), 0);
}

#[cfg(unix)]
#[test]
fn idle_changes_refresh_shared_tools_only_for_subscribed_agents() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let mut record = server("updates");
    record.server.agents = ["codex".into(), "claude".into()].into();
    record.server.tools = ["new".into()].into();
    record.server.args[1] = r#"
        read -r init
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
        read -r notification
        read -r list
        echo '{"jsonrpc":"2.0","id":2,"result":{"tools":[]}}'
        while [ ! -f release ]; do sleep 0.02; done
        echo '{"jsonrpc":"2.0","id":99,"result":false}'
        echo '{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}'
        read -r refresh
        echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"new","inputSchema":{}},{"name":"hidden","inputSchema":{}}]}}'
        read -r call
        echo '{"jsonrpc":"2.0","id":4,"result":{"content":[{"type":"text","text":"called"}]}}'
        read -r done
    "#.into();
    cfg.edit(|s| s.put(None, record)).unwrap();
    let host = Host::new(cfg);
    let mut a = host.handler("codex".into(), root.path().into());
    let mut b = host.handler("claude".into(), root.path().into());
    let mut denied = host.handler("other".into(), root.path().into());
    assert!(a.tools().is_empty());
    assert!(b.tools().is_empty());
    assert!(denied.tools().is_empty());
    let previous = a.tools_revision();
    let private = denied.tools_revision();
    std::fs::write(root.path().join("release"), "").unwrap();
    let start = Instant::now();
    while a.tools_revision() == previous {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::sleep(Duration::from_millis(10));
    }
    let changed = a.tools_revision();
    let tools = a.tools();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "updates__new");
    assert_eq!(a.tools_revision(), changed);
    assert_ne!(b.tools_revision(), previous);
    assert_eq!(denied.tools_revision(), private);
    let call = Call {
        name: "updates__new".into(),
        arguments: Default::default(),
        client: None,
    };
    assert_eq!(b.call_value(call).unwrap()["content"][0]["text"], "called");
}

#[cfg(unix)]
#[test]
fn an_unfinished_eighth_page_fails_instead_of_publishing_partial_tools() {
    let root = tempfile::tempdir().unwrap();
    let cfg = Config::at(root.path().join("settings"));
    let mut record = server("pages");
    record.server.args[1] = r#"
        read -r init
        echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
        read -r notification
        for id in 2 3 4 5 6 7 8 9; do
            read -r list
            printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"item%s","inputSchema":{}}],"nextCursor":"page%s"}}\n' "$id" "$id" "$id"
        done
        read -r done
    "#.into();
    cfg.edit(|s| s.put(None, record.clone())).unwrap();
    let host = Host::new(cfg);
    let result = host.with(&record, root.path().into(), |up| Ok(up.tools.len()));
    assert!(matches!(result, Err(Error::Limit)), "{result:?}");
    assert!(host.recent().unwrap().inventory.is_empty());
}
