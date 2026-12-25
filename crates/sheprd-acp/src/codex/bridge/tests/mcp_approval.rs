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

fn ask(bridge: &mut Bridge, request: Value) -> (i64, Value) {
    let outs = bridge.on_harness(&request);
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
    assert_eq!(params["_meta"][out::MANUAL], true);
    (*asked, params.clone())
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
    let (first, first_request) = ask(&mut bridge, approval(json!(30)));
    let (second, second_request) = ask(&mut bridge, approval(json!("other")));
    let a = &first_request["toolCall"]["toolCallId"];
    let b = &second_request["toolCall"]["toolCallId"];
    assert_ne!(a, b);
    let reply = bridge.on_session(select(second, "accept"));
    assert_eq!(
        harness(&reply[0]),
        &json!({"id": "other", "result": {"action": "accept", "content": {}}})
    );
    assert_eq!(&update(&reply[1])["toolCallId"], b);
    assert_eq!(update(&reply[1])["status"], "completed");
    assert!(bridge.on_session(select(second, "accept")).is_empty());
    let reply = bridge.on_session(select(first, "decline"));
    assert_eq!(
        harness(&reply[0]),
        &json!({"id": 30, "result": {"action": "decline"}})
    );
    assert_eq!(&update(&reply[1])["toolCallId"], a);
}

#[test]
fn dismissing_or_sending_an_unknown_option_cannot_grant_access() {
    let mut bridge = opened();
    for id in [1, 2] {
        let mut request = approval(json!(id));
        request["params"]["_meta"]["persist"] = json!("always");
        let (asked, _) = ask(&mut bridge, request);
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

#[test]
fn computer_use_shows_the_app_question_and_sends_only_the_selected_scope() {
    let mut bridge = opened();
    for scope in ["session", "always"] {
        let mut request = approval(json!(16));
        let message = r#"Allow Computer Use to use "MyApp"?"#;
        request["params"]["message"] = json!(message);
        request["params"]["serverName"] = json!("cua_repl");
        request["params"]["_meta"]["tool_name"] = json!("get_app_state");
        request["params"]["_meta"]["tool_params_display"] = json!([
            {"display_name": "App", "name": "app", "value": "MyApp"}
        ]);
        let (asked, params) = ask(&mut bridge, request);
        let call = &params["toolCall"];
        assert_eq!(call["title"], message);
        let details = call["content"][0]["content"]["text"].as_str().unwrap();
        assert!(details.contains("get_app_state") && details.contains("cua_repl"));
        assert!(
            call["content"][1]["content"]["text"]
                .as_str()
                .unwrap()
                .contains("MyApp")
        );
        assert_eq!(
            params["options"],
            json!([
                {"optionId":"accept","name":"Allow once","kind":"allow_once"},
                {"optionId":"session","name":"Allow for this session","kind":"allow_always"},
                {"optionId":"always","name":"Always allow","kind":"allow_always"},
                {"optionId":"decline","name":"Decline","kind":"reject_once"}
            ])
        );
        let reply = bridge.on_session(select(asked, scope));
        assert_eq!(
            harness(&reply[0]),
            &json!({"id": 16, "result": {
                "action": "accept", "content": {}, "_meta": {"persist": scope}
            }})
        );
    }
}

#[test]
fn only_advertised_scopes_are_offered_once_in_order() {
    for (persist, expected) in [
        (None, vec![]),
        (Some(json!(true)), vec![]),
        (Some(json!(["future", null])), vec![]),
        (Some(json!("session")), vec!["session"]),
        (Some(json!("always")), vec!["always"]),
        (
            Some(json!(["always", "session", "always"])),
            vec!["session", "always"],
        ),
    ] {
        let mut request = approval(json!(1));
        let meta = request["params"]["_meta"].as_object_mut().unwrap();
        meta.remove("persist");
        if let Some(persist) = persist {
            meta.insert("persist".into(), persist);
        }
        let (_, params) = ask(&mut opened(), request);
        let ids: Vec<_> = params["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["optionId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, [vec!["accept"], expected, vec!["decline"]].concat());
    }
}

#[test]
fn unusable_messages_keep_the_tool_and_server_as_the_title() {
    for message in ["  ", "two\nlines", &"é".repeat(500)] {
        let mut request = approval(json!(1));
        request["params"]["message"] = json!(message);
        let (_, params) = ask(&mut opened(), request);
        assert_eq!(
            params["toolCall"]["title"],
            "Allow MCP tool github_create_pull_request on codex_apps?"
        );
        assert!(
            params["toolCall"]["content"]
                .to_string()
                .contains("example/project")
        );
    }
}
