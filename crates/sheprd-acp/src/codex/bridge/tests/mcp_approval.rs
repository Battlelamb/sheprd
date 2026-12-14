use super::*;

fn approval(id: Value) -> Value {
    json!({
        "id": id,
        "method": "mcpServer/elicitation/request",
        "params": {
            "threadId": THREAD, "turnId": "turn-1", "serverName": "codex_apps",
            "mode": "form", "message": "Allow GitHub to create a pull request?",
            "requestedSchema": {"type": "object", "properties": {}},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": "github_create_pull_request",
                "tool_params": {"repository_full_name": "example/project"},
                "persist": ["session", "always"]
            }
        }
    })
}

fn ask(bridge: &mut Bridge, id: Value) -> (i64, String) {
    let outs = bridge.on_harness(&approval(id));
    let [
        Out::Session(Inbound::Request {
            id: wire::RequestId::Number(asked),
            method,
            params,
        }),
    ] = outs.as_slice()
    else {
        panic!("expected a permission request, got {outs:?}");
    };
    assert_eq!(method, "session/request_permission");
    assert_eq!(params["sessionId"], THREAD);
    let call = &params["toolCall"];
    let title = call["title"].as_str().unwrap();
    assert!(title.contains("codex_apps") && title.contains("github_create_pull_request"));
    let details = call["content"].to_string();
    assert!(details.contains("Allow GitHub") && details.contains("example/project"));
    let options = params["options"].as_array().unwrap();
    assert_eq!(options.len(), 2);
    assert_eq!(options[0]["optionId"], "accept");
    assert_eq!(options[0]["_meta"][out::MANUAL], true);
    assert_eq!(options[1]["kind"], "reject_once");
    (*asked, call["toolCallId"].as_str().unwrap().to_owned())
}

fn select(id: i64, option: &str) -> Inbound {
    Inbound::Response {
        id: wire::RequestId::Number(id),
        result: Ok(json!({"outcome": {"outcome": "selected", "optionId": option}})),
    }
}

#[test]
fn concurrent_tool_approvals_are_manual_and_answered_once_by_id() {
    let mut bridge = opened();
    prompt(&mut bridge, 2);
    let (first, a) = ask(&mut bridge, json!(30));
    let (second, b) = ask(&mut bridge, json!("other"));
    assert_ne!(a, b);
    let reply = bridge.on_session(select(second, "accept"));
    assert_eq!(
        harness(&reply[0]),
        &json!({"id": "other", "result": {"action": "accept", "content": {}}})
    );
    assert_eq!(update(&reply[1])["toolCallId"], b);
    assert_eq!(update(&reply[1])["status"], "completed");
    assert!(bridge.on_session(select(second, "accept")).is_empty());
    let reply = bridge.on_session(select(first, "decline"));
    assert_eq!(
        harness(&reply[0]),
        &json!({"id": 30, "result": {"action": "decline"}})
    );
    assert_eq!(update(&reply[1])["toolCallId"], a);
}

#[test]
fn dismissing_or_sending_an_unknown_option_cannot_grant_access() {
    let mut bridge = opened();
    for id in [1, 2] {
        let (asked, _) = ask(&mut bridge, json!(id));
        let response = if id == 1 {
            Inbound::Response {
                id: wire::RequestId::Number(asked),
                result: Ok(json!({"outcome": {"outcome": "cancelled"}})),
            }
        } else {
            select(asked, "session")
        };
        let reply = bridge.on_session(response);
        assert_eq!(
            harness(&reply[0]),
            &json!({"id": id, "result": {"action": "cancel"}})
        );
    }
}

#[test]
fn unrelated_or_incomplete_elicitations_do_not_offer_approval() {
    let mut bridge = opened();
    let mut template = approval(json!(42));
    template["params"]["_meta"]["codex_requires_user_input"] = json!(false);
    template["params"]["requestedSchema"]["required"] = json!([]);
    for (path, value) in [
        ("/params/mode", json!("url")),
        ("/params/_meta/codex_requires_user_input", json!(true)),
        ("/params/requestedSchema/required", json!(["name"])),
        ("/params/serverName", json!("untrusted\nserver")),
        ("/params/_meta", Value::Null),
        ("/params/_meta/codex_approval_kind", json!("browser_auth")),
        ("/params/_meta/tool_name", json!("")),
        ("/params/requestedSchema", Value::Null),
        (
            "/params/requestedSchema/properties",
            json!({"name": {"type": "string"}}),
        ),
    ] {
        let mut request = template.clone();
        *request.pointer_mut(path).unwrap() = value;
        let outs = bridge.on_harness(&request);
        assert_eq!(harness(&outs[0])["error"]["code"], -32601, "{path}");
    }
    assert!(bridge.asks.is_empty());
}

#[test]
fn approval_uses_the_display_parameters_and_bounds_the_preview() {
    let mut bridge = opened();
    let mut request = approval(json!(10));
    request["params"]["_meta"]["tool_params_display"] = json!([
        {"name": "description", "value": "é".repeat(3000)}
    ]);
    let outs = bridge.on_harness(&request);
    let Out::Session(Inbound::Request { params, .. }) = &outs[0] else {
        panic!("expected an approval");
    };
    let preview = params["toolCall"]["content"][1]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(preview.contains("description"));
    assert!(preview.ends_with('…'));
    assert!(!params.to_string().contains("example/project"));
}
