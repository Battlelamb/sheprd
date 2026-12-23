//! Which project and worktree a session's leases carry.

use super::*;
use sheprd_machine_broker_client::protocol::{OwnerContext, Reply};

type Engine = Arc<BrokerEngine<MockBackend>>;

/// The names every claim and fork was made under, oldest first.
fn claimants(engine: &Engine) -> Vec<String> {
    let audit = Request::Audit {
        since: None,
        limit: None,
    };
    let Reply::Audit { entries } = engine.handle(audit).unwrap() else {
        panic!("expected audit");
    };
    entries
        .iter()
        .filter(|entry| ["claim", "claim_image", "fork"].contains(&entry.action.as_str()))
        .map(|entry| entry.owner.as_ref().unwrap().display_name())
        .collect()
}

fn tool_call(name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
}

fn stdio_session(engine: &Engine, context: Option<OwnerContext>, calls: &[Value]) -> Vec<Value> {
    let owner = Owner::new("mcp-test", "MCP Client", OwnerKind::Agent)
        .unwrap()
        .with_context(context);
    let transport = InProcessTransport::new(Arc::clone(engine));
    let mut input = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-11-25", "clientInfo": { "name": "Cursor" } }
    })
    .to_string();
    for (index, call) in calls.iter().enumerate() {
        let mut call = call.clone();
        call["id"] = json!(index + 2);
        input.push_str(&format!("\n{call}"));
    }
    input.push('\n');
    let output = Arc::new(Mutex::new(Vec::new()));
    serve_stdio(
        BufReader::new(std::io::Cursor::new(input.into_bytes())),
        SharedWriter(Arc::clone(&output)),
        BrokerMcpHandler::new(transport, owner, true, None),
    )
    .unwrap();
    String::from_utf8(output.lock().unwrap().clone())
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn the_sessions_checkout_wins_over_what_the_agent_reports() {
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let context = OwnerContext::new("forecast", Some("week-view".into())).unwrap();
    let claim = json!({ "name": "dev-mac", "project": "other" });
    stdio_session(&engine, Some(context), &[tool_call("vm_claim", claim)]);
    assert_eq!(claimants(&engine), ["Cursor (forecast / week-view)"]);
}

#[test]
fn an_agent_can_report_where_it_works_and_its_forks_keep_it() {
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let replies = stdio_session(
        &engine,
        None,
        &[
            tool_call("vm_claim", json!({ "name": "dev-mac" })),
            tool_call("vm_release", json!({ "name": "dev-mac" })),
            tool_call(
                "vm_claim",
                json!({ "name": "dev-mac", "project": "storefront", "worktree": "apple-pay" }),
            ),
            tool_call(
                "vm_fork",
                json!({ "name": "dev-mac", "new_name": "dev-mac-2" }),
            ),
        ],
    );
    assert_eq!(replies.len(), 4);
    assert_eq!(
        claimants(&engine),
        [
            "Cursor",
            "Cursor (storefront / apple-pay)",
            "Cursor (storefront / apple-pay)"
        ]
    );
}

#[test]
fn a_path_is_refused_as_a_project_before_anything_is_claimed() {
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let claim = json!({ "name": "dev-mac", "project": "/Users/me/forecast" });
    let replies = stdio_session(&engine, None, &[tool_call("vm_claim", claim)]);
    assert_eq!(replies[0]["result"]["isError"], true);
    assert!(replies[0].to_string().contains("not a path"));
    assert!(claimants(&engine).is_empty());
}

#[test]
fn http_sessions_of_one_key_carry_their_own_projects() {
    let dir = TempDir::new().unwrap();
    let tokens = Arc::new(TokenStore::new(dir.path().join("tokens.json")));
    let (_, token) = tokens.create("Moltis", OwnerKind::Agent).unwrap();
    let engine = Arc::new(BrokerEngine::new(MockBackend::new(2)));
    let handle = serve_http(
        HttpMcpConfig::loopback(0),
        Arc::clone(&engine),
        Arc::clone(&tokens),
    )
    .unwrap();
    let post = |headers: &str, body: &Value| {
        let body = body.to_string();
        send_http(
            handle.addr(),
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    };
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-11-25", "clientInfo": { "name": "x" } }
    });

    for (headers, prefix) in [
        (
            "X-Sheprd-Project: forecast\r\nX-Sheprd-Worktree: week-view\r\n",
            "a",
        ),
        ("X-Sheprd-Project: storefront\r\n", "b"),
        ("", "c"),
    ] {
        let (status, reply, _) = post(headers, &init);
        assert_eq!(status, 200);
        let (_, session) = reply
            .iter()
            .find(|(key, _)| key == "mcp-session-id")
            .unwrap();
        let claim = json!({ "image": "macos-base", "name_prefix": prefix });
        let (status, _, body) = post(
            &format!("Mcp-Session-Id: {session}\r\n"),
            &tool_call("vm_claim", claim),
        );
        assert_eq!(status, 200, "{body}");
    }
    assert_eq!(
        claimants(&engine),
        [
            "Moltis (forecast / week-view)",
            "Moltis (storefront)",
            "Moltis"
        ]
    );

    let (status, _, body) = post("X-Sheprd-Project: /Users/me/forecast\r\n", &init);
    assert_eq!(status, 400);
    assert!(body.contains("not a path"), "{body}");
    handle.shutdown();
}
