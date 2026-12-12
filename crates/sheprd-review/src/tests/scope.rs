//! OAuth scopes: asked for at registration and authorization, and reported as
//! their own error when a saved sign-in lacks them.

use super::spawn_mock_server;
use crate::{Client, Error, PullRequestTarget, mcp::decode_tool_result, oauth};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// Starts a sign-in against a server whose protected resource advertises
/// `scopes`, returning the scope sent at registration and at authorization.
fn requested_scopes(scopes: Option<Value>) -> (String, String) {
    let registered = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&registered);
    // The metadata names the server's own address, known only once it listens.
    let base = Arc::new(Mutex::new(String::new()));
    let own = Arc::clone(&base);
    let url = spawn_mock_server(move |_, path, body| {
        let own = own.lock().unwrap().clone();
        let reply = match path {
            "/.well-known/oauth-protected-resource" => {
                let mut prm = json!({ "resource":own, "authorization_servers": [own] });
                if let Some(scopes) = &scopes {
                    prm["scopes_supported"] = scopes.clone();
                }
                prm
            }
            "/.well-known/oauth-authorization-server" => json!({
                "issuer": own,
                "authorization_endpoint": format!("{own}/auth"),
                "token_endpoint": format!("{own}/token"),
                "registration_endpoint": format!("{own}/register"),
                // As on auth.greptile.com, which accepts `write` unlisted.
                "scopes_supported": ["offline_access", "offline", "openid", "read"],
            }),
            "/register" => {
                let request: Value = serde_json::from_str(body).unwrap();
                *seen.lock().unwrap() = request["scope"].as_str().unwrap_or("").to_owned();
                json!({ "client_id": "client-1" })
            }
            _ => return (404, "application/json", "{}".to_owned()),
        };
        (200, "application/json", reply.to_string())
    });
    *base.lock().unwrap() = url.clone();

    let pending = oauth::start(&url, true, None).unwrap();
    let authorize = url::Url::parse(&pending.authorize_url).unwrap();
    let authorized = authorize
        .query_pairs()
        .find(|(key, _)| key == "scope")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    let registered = registered.lock().unwrap().clone();
    (registered, authorized)
}

#[test]
fn sign_in_asks_for_the_scopes_the_tools_need() {
    let all = "read write offline_access".to_owned();
    let advertised = json!(["read", "write", "offline_access"]);
    assert_eq!(
        requested_scopes(Some(advertised)),
        (all.clone(), all.clone())
    );
    // A server that advertises no scopes is asked for all of them.
    assert_eq!(requested_scopes(None), (all.clone(), all));
    // One that lacks a scope is not asked for it.
    let fewer = "read offline_access".to_owned();
    assert_eq!(
        requested_scopes(Some(json!(["openid", "offline_access", "read"]))),
        (fewer.clone(), fewer)
    );
}

#[test]
fn missing_scope_is_reported_instead_of_empty_insights() {
    let refusal = json!({
        "isError": true,
        "content": [{ "type": "text", "text": "Insufficient scope. Required: read" }]
    });
    assert!(matches!(
        decode_tool_result(&refusal),
        Err(Error::InsufficientScope)
    ));

    let base = spawn_mock_server(move |_, _, body| {
        let request: Value = serde_json::from_str(body).unwrap();
        let result = if request["method"] == "tools/call" {
            refusal.clone()
        } else {
            json!({ "capabilities": {} })
        };
        let reply = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
        (200, "application/json", reply.to_string())
    });
    let token = SecretString::from("unscoped_token".to_owned());
    let mut client = Client::new(base, true, token, None, Duration::from_secs(5)).unwrap();
    let pull = PullRequestTarget::from_url("https://github.com/acme/app/pull/9", None).unwrap();
    for pulls in [&[pull][..], &[]] {
        assert!(matches!(
            client.fetch_chat_insights("acme/app", pulls, true),
            Err(Error::InsufficientScope)
        ));
    }
}
