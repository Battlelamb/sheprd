#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::{
    Client, Error, FindingKind, FindingStatus, FindingsFilter, PullRequestTarget, RepoRef,
    SavedCredential, ServiceConfig, Severity,
    client::build_analytics_filter_args,
    config::validate_api_url,
    mcp::{decode_tool_result, parse_sse_json},
    model::{clean_https_url, clean_line},
    oauth::pkce_challenge,
};
use chrono::{TimeZone, Utc};
use secrecy::SecretString;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

mod callback;
mod config;
// The private credential file exists only on POSIX; Windows refuses it.
#[cfg(unix)]
mod store;
#[cfg(unix)]
mod vault_capture;

mod scope;
mod titles;

#[test]
fn api_url_validation_allows_https_and_loopback_only() {
    assert_eq!(
        validate_api_url("https://api.greptile.com/").unwrap(),
        "https://api.greptile.com"
    );
    assert_eq!(
        validate_api_url("http://127.0.0.1:8080/").unwrap(),
        "http://127.0.0.1:8080"
    );
    assert_eq!(
        validate_api_url("http://localhost:3000").unwrap(),
        "http://localhost:3000"
    );
    assert!(matches!(
        validate_api_url("http://api.greptile.com"),
        Err(Error::InvalidApiUrl)
    ));
    assert!(matches!(
        validate_api_url("https://user:pass@api.greptile.com"),
        Err(Error::InvalidApiUrl)
    ));
    assert!(matches!(
        validate_api_url("ftp://api.greptile.com"),
        Err(Error::InvalidApiUrl)
    ));
}

#[test]
fn analytics_filter_never_sends_empty_arrays_or_unpaired_times() {
    let empty = build_analytics_filter_args(&FindingsFilter::default());
    assert_eq!(empty, json!({}));

    let start = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    let end = Utc.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap();
    let unpaired = build_analytics_filter_args(&FindingsFilter {
        start_time: Some(start),
        end_time: None,
        severities: vec![Severity::Info],
        ..FindingsFilter::default()
    });
    assert!(unpaired.get("startTime").is_none());
    assert!(unpaired.get("severities").is_none());

    let full = build_analytics_filter_args(&FindingsFilter {
        severities: vec![Severity::P0, Severity::P1],
        security: Some(true),
        statuses: vec![FindingStatus::Open],
        repository_names: vec!["acme/web".into()],
        author_logins: vec![],
        search: Some("sql".into()),
        start_time: Some(start),
        end_time: Some(end),
    });
    assert_eq!(full["security"], json!(true));
    assert_eq!(full["severities"], json!(["P0", "P1"]));
    assert_eq!(full["statuses"], json!(["open"]));
    assert_eq!(full["repositoryNames"], json!(["acme/web"]));
    assert!(full.get("authorLogins").is_none());
    assert!(full.get("startTime").is_some());
    assert!(full.get("endTime").is_some());
}

#[test]
fn sse_and_tool_result_decoding_handles_errors_and_tenant_required() {
    let sse = b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"{\\\"ok\\\":true}\"}]}}\n\n";
    let parsed = parse_sse_json(&sse[..], &json!(1)).unwrap();
    let tool = decode_tool_result(&parsed["result"]).unwrap();
    assert_eq!(tool["ok"], json!(true));

    let tenant_err = json!({
        "isError": true,
        "content": [{ "type": "text", "text": "{\"error\":\"tenant_required\"}" }]
    });
    assert!(matches!(
        decode_tool_result(&tenant_err),
        Err(Error::TenantRequired)
    ));
}

#[test]
fn sanitization_and_pkce_challenge() {
    assert_eq!(
        clean_line("  Hello\u{202E}\x07  world\n\t! ", 64),
        "Hello world !"
    );
    assert_eq!(clean_https_url(Some("http://evil.example/x")), None);
    assert_eq!(
        clean_https_url(Some("https://github.com/acme/app/pull/42")).as_deref(),
        Some("https://github.com/acme/app/pull/42")
    );
    // RFC 7636 Appendix B test vector:
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

fn spawn_mock_server(
    handler: impl Fn(&str, &str, &str) -> (u16, &'static str, String) + Send + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none()
                    && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&raw[..pos]);
                    for line in headers.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && raw.len() >= end + content_len
                {
                    break;
                }
            }
            let Some(end) = header_end else {
                continue;
            };
            let head = String::from_utf8_lossy(&raw[..end - 4]);
            let mut lines = head.lines();
            let first = lines.next().unwrap_or("");
            let mut parts = first.split_whitespace();
            let method = parts.next().unwrap_or("GET");
            let path = parts.next().unwrap_or("/");
            let body = String::from_utf8_lossy(&raw[end..end + content_len]);
            let (status, content_type, reply_body) = handler(method, path, &body);
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nMcp-Session-Id: sess-42\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    format!("http://{addr}")
}

#[test]
fn mcp_client_fetches_account_pr_reviews_and_security_findings() {
    let base = spawn_mock_server(|_method, path, body| {
        assert_eq!(path, "/mcp");
        let req: Value = serde_json::from_str(body).unwrap();
        let method = req["method"].as_str().unwrap_or("");
        let id = req.get("id").cloned().unwrap_or(json!(1));
        if method == "initialize" {
            return (
                200,
                "application/json",
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "protocolVersion": "2025-03-26", "capabilities": {} }
                })
                .to_string(),
            );
        }
        if method == "notifications/initialized" {
            return (202, "application/json", "{}".to_owned());
        }
        if method == "tools/list" {
            // Older servers: no tools/list, so every tool is assumed.
            let reply = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } });
            return (200, "application/json", reply.to_string());
        }
        let tool = req["params"]["name"].as_str().unwrap_or("");
        let tool_json = match tool {
            "get_me" => json!({
                "user": { "email": "dev@acme.io", "name": "Dev" },
                "organizations": [{ "id": "org-1", "handle": "acme", "name": "Acme", "role": "admin" }]
            }),
            "get_merge_request" => json!({
                "mergeRequest": {
                    "title": "Add auth middleware",
                    "state": "open",
                    "url": "https://github.com/acme/app/pull/17"
                },
                "reviewAnalysis": {
                    "confidenceScore": 4,
                    "unaddressedCount": 1,
                    "addressedCount": 2
                },
                "comments": {
                    "greptile": [
                        {
                            "id": "c-1",
                            "isGreptileComment": true,
                            "addressed": false,
                            "severity": "P1",
                            "body": "Missing nil check before dereferencing session user.",
                            "filePath": "src/auth/middleware.rs",
                            "lineStart": 42,
                            "lineEnd": 45,
                            "suggestedCode": "if let Some(user) = session.user() { ... }"
                        },
                        {
                            "id": "c-done",
                            "isGreptileComment": true,
                            "addressed": true,
                            "severity": "P2",
                            "body": "<a href=\"\"><img alt=\"P2\" src=\"https://greptile-static-assets.s3.amazonaws.com/badges/p2.svg\" align=\"top\"></a> **Close the file handle**",
                            "filePath": "src/io.rs",
                            "lineStart": 7
                        },
                        {
                            "id": "c-human",
                            "isGreptileComment": false,
                            "body": "LGTM"
                        }
                    ]
                }
            }),
            "list_analytics_findings" => {
                let security = req["params"]["arguments"]
                    .get("security")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if security {
                    json!({
                        "findings": [{
                            "id": "sec-1",
                            "title": "SQL injection in query builder",
                            "body": "Untrusted tenant filter is interpolated into raw SQL.",
                            "severity": "P0",
                            "security": true,
                            "status": "open",
                            "prNumber": 17,
                            "filePath": "src/db/query.rs",
                            "lineStart": 108,
                            "cwe": "CWE-89",
                            "url": "https://app.greptile.com/security/sec-1"
                        }],
                        "summary": { "total": 1, "open": 1, "securityOpen": 1 }
                    })
                } else {
                    json!({
                        "findings": [{
                            "id": "rev-2",
                            "title": "Unbounded retry loop on 503",
                            "body": "Add exponential backoff with a max attempt cap.",
                            "severity": "P2",
                            "security": false,
                            "status": "open",
                            "filePath": "src/net/retry.rs",
                            "lineStart": 21
                        }]
                    })
                }
            }
            other => panic!("unexpected tool: {other}"),
        };
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": tool_json.to_string() }]
            }
        });
        // Exercise SSE framing on analytics calls and JSON on others.
        if tool == "list_analytics_findings" {
            (
                200,
                "text/event-stream",
                format!("event: message\ndata: {payload}\n\n"),
            )
        } else {
            (200, "application/json", payload.to_string())
        }
    });

    let config = ServiceConfig {
        api_url: Some(base),
        ..ServiceConfig::default()
    };
    let cred = SavedCredential::ApiKey {
        token: SecretString::from("grp_test_token".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    let mut client = Client::from_credential(&config, &cred).unwrap();
    let me = client.get_me().unwrap();
    assert_eq!(me.email.as_deref(), Some("dev@acme.io"));
    assert_eq!(me.organizations.len(), 1);
    assert_eq!(me.organizations[0].handle, "acme");

    let pr = PullRequestTarget {
        repository: "acme/app".into(),
        remote: "github".into(),
        default_branch: "main".into(),
        pr_number: 17,
        remote_url: None,
    };
    let insights = client.fetch_chat_insights("acme/app", &[pr], true).unwrap();
    assert_eq!(insights.reviews.len(), 1);
    assert_eq!(insights.reviews[0].confidence_score, Some(4));
    // rev-2 is on no pull request of this chat's, so it is left out.
    assert_eq!(insights.review_findings.len(), 1);
    assert_eq!(insights.review_findings[0].severity, Severity::P1);
    assert_eq!(
        insights.review_findings[0].location().as_deref(),
        Some("src/auth/middleware.rs:42-45")
    );
    assert_eq!(insights.resolved_findings.len(), 1);
    assert_eq!(insights.resolved_findings[0].id, "c-done");
    assert_eq!(insights.resolved_findings[0].title, "Close the file handle");
    assert_eq!(insights.security_findings.len(), 1);
    assert_eq!(insights.security_findings[0].kind, FindingKind::Security);
    assert_eq!(insights.security_findings[0].severity, Severity::P0);
    assert_eq!(
        insights.security_findings[0].rule.as_deref(),
        Some("CWE-89")
    );
    assert!(!insights.incomplete);
}

#[test]
fn chat_insights_flag_failed_finding_reads_as_incomplete() {
    let base = spawn_mock_server(|_method, _path, body| {
        let req: Value = serde_json::from_str(body).unwrap();
        let method = req["method"].as_str().unwrap_or("");
        let id = req.get("id").cloned().unwrap_or(json!(1));
        if method == "initialize" {
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "capabilities": {} } });
            return (200, "application/json", reply.to_string());
        }
        if method == "notifications/initialized" {
            return (202, "application/json", "{}".to_owned());
        }
        if method == "tools/list" {
            // Older servers: no tools/list, so every tool is assumed.
            let reply = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } });
            return (200, "application/json", reply.to_string());
        }
        let tool = req["params"]["name"].as_str().unwrap_or("");
        let reply = match tool {
            "get_merge_request" => {
                let review = json!({
                    "mergeRequest": { "title": "Add cache", "state": "open" },
                    "reviewAnalysis": { "confidenceScore": 5, "unaddressedCount": 2 }
                });
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": review.to_string() }] }
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32603, "message": "upstream unavailable" }
            }),
        };
        (200, "application/json", reply.to_string())
    });
    let config = ServiceConfig {
        api_url: Some(base),
        ..ServiceConfig::default()
    };
    let cred = SavedCredential::ApiKey {
        token: SecretString::from("grp_test_token".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    let mut client = Client::from_credential(&config, &cred).unwrap();
    let pr = PullRequestTarget {
        repository: "acme/app".into(),
        remote: "github".into(),
        default_branch: "main".into(),
        pr_number: 9,
        remote_url: None,
    };
    let insights = client.fetch_chat_insights("acme/app", &[pr], true).unwrap();
    assert_eq!(insights.best_confidence(), Some(5));
    assert_eq!(insights.total_open(), 0);
    assert!(insights.incomplete);
}

#[test]
fn v2_rest_endpoints_work_over_http() {
    let base = spawn_mock_server(|method, path, _body| match (method, path) {
        ("GET", p) if p.starts_with("/v2/repositories/") => (
            200,
            "application/json",
            json!({
                "repository": "acme/app",
                "remote": "github",
                "branch": "main",
                "status": "COMPLETED",
                "filesProcessed": 120,
                "numFiles": 120
            })
            .to_string(),
        ),
        ("POST", "/v2/search") => (
            200,
            "application/json",
            json!([{
                "repository": "acme/app",
                "filepath": "src/auth.rs",
                "linestart": 10,
                "lineend": 30,
                "summary": "JWT verification"
            }])
            .to_string(),
        ),
        ("POST", "/v2/query") => (
            200,
            "application/json",
            json!({
                "message": "Authentication uses RS256 JWT tokens.",
                "sources": [{
                    "repository": "acme/app",
                    "filepath": "src/auth.rs",
                    "linestart": 10,
                    "lineend": 30,
                    "summary": "JWT verification"
                }]
            })
            .to_string(),
        ),
        _ => (404, "application/json", "{}".to_owned()),
    });
    let client = Client::new(
        base,
        true,
        SecretString::from("grp_key".to_owned()),
        None,
        Duration::from_secs(5),
    )
    .unwrap();
    let repo = RepoRef {
        remote: "github".into(),
        repository: "acme/app".into(),
        branch: "main".into(),
    };
    let status = client.repository_status(&repo, None).unwrap();
    assert_eq!(status.status, "COMPLETED");
    let hits = client
        .search("jwt", std::slice::from_ref(&repo), None)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].filepath, "src/auth.rs");
    let answer = client
        .query("How does auth work?", &[repo], false, None)
        .unwrap();
    assert!(answer.message.contains("RS256"));
    assert_eq!(answer.sources.len(), 1);
}

#[test]
fn pull_request_target_from_url_parses_github_and_gitlab() {
    let gh =
        PullRequestTarget::from_url("https://github.com/acme/app/pull/42/files", Some("develop"))
            .unwrap();
    assert_eq!(gh.repository, "acme/app");
    assert_eq!(gh.remote, "github");
    assert_eq!(gh.default_branch, "develop");
    assert_eq!(gh.pr_number, 42);
    assert_eq!(gh.remote_url, None);

    let ghe =
        PullRequestTarget::from_url("https://ghe.acme.internal/team/svc/pull/9", None).unwrap();
    assert_eq!(ghe.repository, "team/svc");
    assert_eq!(ghe.remote, "github");
    assert_eq!(ghe.default_branch, "main");
    assert_eq!(ghe.pr_number, 9);
    assert_eq!(ghe.remote_url.as_deref(), Some("https://ghe.acme.internal"));

    let gl = PullRequestTarget::from_url(
        "https://gitlab.com/acme/platform/api/-/merge_requests/108",
        Some("trunk"),
    )
    .unwrap();
    assert_eq!(gl.repository, "acme/platform/api");
    assert_eq!(gl.remote, "gitlab");
    assert_eq!(gl.default_branch, "trunk");
    assert_eq!(gl.pr_number, 108);
    assert_eq!(gl.remote_url, None);

    let gl_self =
        PullRequestTarget::from_url("https://git.corp.example/org/app/-/merge_requests/7", None)
            .unwrap();
    assert_eq!(gl_self.remote, "gitlab");
    assert_eq!(
        gl_self.remote_url.as_deref(),
        Some("https://git.corp.example")
    );

    assert!(PullRequestTarget::from_url("http://github.com/acme/app/pull/1", None).is_err());
    assert!(PullRequestTarget::from_url("https://github.com/acme/app/issues/1", None).is_err());
    assert!(PullRequestTarget::from_url("https://github.com/acme/app/pull/0", None).is_err());
}

#[test]
fn trigger_code_review_and_code_review_polling_work_over_mcp() {
    let base = spawn_mock_server(|_method, _path, body| {
        let req: Value = serde_json::from_str(body).unwrap();
        let method = req["method"].as_str().unwrap_or("");
        let id = req.get("id").cloned().unwrap_or(json!(1));
        if method == "initialize" {
            return (
                200,
                "application/json",
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "protocolVersion": "2025-03-26", "capabilities": {} }
                })
                .to_string(),
            );
        }
        if method == "notifications/initialized" {
            return (202, "application/json", "{}".to_owned());
        }
        if method == "tools/list" {
            // Older servers: no tools/list, so every tool is assumed.
            let reply = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Method not found" } });
            return (200, "application/json", reply.to_string());
        }
        let tool = req["params"]["name"].as_str().unwrap_or("");
        let args = &req["params"]["arguments"];
        let payload = match tool {
            "trigger_code_review" => {
                assert_eq!(args["name"], "acme/app");
                assert_eq!(args["remote"], "github");
                assert_eq!(args["defaultBranch"], "main");
                assert_eq!(args["prNumber"], 42);
                assert_eq!(args["remoteUrl"], "https://ghe.acme.internal");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": json!({
                                "status": "queued",
                                "reviewId": "rev-run-99",
                                "message": "Code review queued for acme/app#42"
                            }).to_string()
                        }]
                    }
                })
            }
            "list_code_reviews" => {
                assert_eq!(args["prNumber"], 42);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": json!({
                                "reviews": [{
                                    "id": "rev-run-99",
                                    "repository": "acme/app",
                                    "prNumber": 42,
                                    "status": "in_progress",
                                    "summary": "Analyzing 6 files"
                                }]
                            }).to_string()
                        }]
                    }
                })
            }
            "get_code_review" => {
                assert_eq!(args["reviewId"], "rev-run-99");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": json!({
                                "id": "rev-run-99",
                                "repository": "acme/app",
                                "prNumber": 42,
                                "status": "completed",
                                "confidenceScore": 4,
                                "summary": "Looks safe after fixing SQLi"
                            }).to_string()
                        }]
                    }
                })
            }
            other => panic!("unexpected tool: {other}"),
        };
        (200, "application/json", payload.to_string())
    });

    let mut client = Client::new(
        base,
        true,
        SecretString::from("grp_key".to_owned()),
        None,
        Duration::from_secs(5),
    )
    .unwrap();

    // Unsupported remote fails validation without hitting the network.
    let bad = PullRequestTarget {
        repository: "acme/app".into(),
        remote: "azure".into(),
        default_branch: "main".into(),
        pr_number: 42,
        remote_url: None,
    };
    assert!(matches!(
        client.trigger_code_review(&bad),
        Err(Error::InvalidTarget(_))
    ));

    let target = PullRequestTarget {
        repository: "acme/app".into(),
        remote: "github".into(),
        default_branch: "main".into(),
        pr_number: 42,
        remote_url: Some("https://ghe.acme.internal".into()),
    };
    let queued = client.trigger_code_review(&target).unwrap();
    assert_eq!(queued.repository, "acme/app");
    assert_eq!(queued.pr_number, 42);
    assert_eq!(queued.status.as_deref(), Some("queued"));
    assert_eq!(queued.review_id.as_deref(), Some("rev-run-99"));
    assert!(queued.message.contains("acme/app#42"));

    let runs = client.list_code_reviews(Some(&target), 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].id, "rev-run-99");
    assert_eq!(runs[0].status.as_deref(), Some("in_progress"));

    let done = client.get_code_review("rev-run-99").unwrap();
    assert_eq!(done.status.as_deref(), Some("completed"));
    assert_eq!(done.confidence_score, Some(4));
}

#[test]
fn server_error_messages_are_cleaned_and_capped_for_display() {
    let base = spawn_mock_server(|_, _, body| {
        let req: Value = serde_json::from_str(body).unwrap();
        let id = req.get("id").cloned().unwrap_or(json!(1));
        if req["method"] == "initialize" {
            let reply = json!({ "jsonrpc": "2.0", "id": id, "result": { "capabilities": {} } });
            return (200, "application/json", reply.to_string());
        }
        if req["method"] == "notifications/initialized" {
            return (202, "application/json", "{}".to_owned());
        }
        let message = format!("bad\u{202e}gnp.exe\nnext{}", "x".repeat(5_000));
        let reply =
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": message } });
        (200, "application/json", reply.to_string())
    });
    let config = ServiceConfig {
        api_url: Some(base),
        ..ServiceConfig::default()
    };
    let cred = SavedCredential::ApiKey {
        token: SecretString::from("grp_test_token".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    let mut client = Client::from_credential(&config, &cred).unwrap();
    let Err(Error::Mcp { message, .. }) = client.get_me() else {
        panic!("expected an MCP error");
    };
    assert!(!message.contains('\u{202e}'));
    assert!(!message.contains('\n'));
    assert!(message.chars().count() <= 241);
}

#[test]
fn custom_server_without_an_authorization_server_never_falls_back_to_greptile() {
    // Metadata that names no authorization server, then an empty list.
    for prm in [
        json!({ "resource": "x" }),
        json!({ "authorization_servers": [] }),
    ] {
        let base = spawn_mock_server(move |_method, path, _body| {
            assert_eq!(path, "/.well-known/oauth-protected-resource");
            (200, "application/json", prm.to_string())
        });
        assert!(matches!(
            crate::oauth::discover(&base, true),
            Err(Error::OAuth(_))
        ));
    }
}

#[test]
fn a_failed_pull_request_read_without_security_tools_is_incomplete() {
    let base = spawn_mock_server(|_method, _path, body| {
        let req: Value = serde_json::from_str(body).unwrap();
        let id = req.get("id").cloned().unwrap_or(json!(1));
        let result = match req["method"].as_str().unwrap_or("") {
            "initialize" => json!({ "capabilities": {} }),
            "notifications/initialized" => return (202, "application/json", "{}".to_owned()),
            // Findings, but no repository-wide security pass to fall back on.
            "tools/list" => json!({ "tools": [
                { "name": "get_me" },
                { "name": "get_merge_request" },
                { "name": "list_merge_request_comments" }
            ] }),
            _ => {
                let reply = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": "upstream unavailable" } });
                return (200, "application/json", reply.to_string());
            }
        };
        let reply = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        (200, "application/json", reply.to_string())
    });
    let config = ServiceConfig {
        api_url: Some(base),
        ..ServiceConfig::default()
    };
    let cred = SavedCredential::ApiKey {
        token: SecretString::from("grp_test_token".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    let mut client = Client::from_credential(&config, &cred).unwrap();
    let target = PullRequestTarget::from_url("https://github.com/acme/app/pull/7", None).unwrap();
    let insights = client
        .fetch_chat_insights("acme/app", &[target], true)
        .unwrap();
    assert!(insights.incomplete);
}
