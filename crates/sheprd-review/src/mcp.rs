//! Streamable HTTP MCP (JSON-RPC 2.0) transport for `POST <api_url>/mcp`.
//!
//! Handles both direct `application/json` replies and `text/event-stream` SSE
//! frames, tracks `Mcp-Session-Id` across tool calls, enforces response size
//! bounds, and redacts bearer tokens in logs and errors.

use crate::{Error, Result};
use chrono::Utc;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};
use sheprd_updater::rate_limit_reset;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use zeroize::Zeroizing;

/// Default per-request HTTP timeout.
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
/// MCP protocol revision advertised during `initialize`.
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

/// Most `tools/list` pages followed.
const MAX_TOOL_PAGES: usize = 8;
/// Most tool names kept from `tools/list`.
const MAX_TOOLS: usize = 256;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) use sheprd_mcp::client::http::build_agent;
#[cfg(test)]
pub(crate) use sheprd_mcp::client::http::parse_sse_json;
pub(crate) fn read_bounded(
    response: ureq::http::Response<ureq::Body>,
) -> Result<Zeroizing<Vec<u8>>> {
    Ok(sheprd_mcp::client::http::read_bounded(response)?)
}
/// Stateful Streamable HTTP MCP session against `<api_url>/mcp`.
pub(crate) struct McpTransport {
    agent: ureq::Agent,
    endpoint: String,
    token: SecretString,
    tenant: Option<String>,
    session_id: Option<String>,
    initialized: bool,
}

impl McpTransport {
    pub(crate) fn new(
        api_url: &str,
        custom_server: bool,
        token: SecretString,
        tenant: Option<String>,
        timeout: Duration,
    ) -> Self {
        let base = api_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/mcp") {
            base.to_owned()
        } else {
            format!("{base}/mcp")
        };
        Self {
            agent: build_agent(custom_server, timeout),
            endpoint,
            token,
            tenant: tenant.filter(|s| !s.trim().is_empty()),
            session_id: None,
            initialized: false,
        }
    }

    /// Calls an MCP tool by name and decodes its structured or JSON-text result.
    pub(crate) fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value> {
        self.ensure_initialized()?;
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        });
        let result = self.rpc(payload)?;
        decode_tool_result(&result)
    }

    /// Names of the tools the server lists (`tools/list`), following up to
    /// [`MAX_TOOL_PAGES`] pages of `nextCursor`.
    pub(crate) fn list_tools(&mut self) -> Result<Vec<String>> {
        self.ensure_initialized()?;
        let mut names = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.rpc(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/list",
                "params": params,
            }))?;
            let Some(tools) = result.get("tools").and_then(Value::as_array) else {
                // Not a tools/list answer: the caller assumes every tool.
                return Err(Error::Mcp {
                    code: -32601,
                    message: "tools/list returned no tools array".to_owned(),
                });
            };
            for tool in tools {
                if let Some(name) = tool.get("name").and_then(Value::as_str)
                    && names.len() < MAX_TOOLS
                {
                    names.push(crate::model::clean_line(name, 80));
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(names)
    }

    fn ensure_initialized(&mut self) -> Result<()> {
        if self.initialized {
            return Ok(());
        }
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let init = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "sheprd",
                    "version": sheprd_updater::APP_VERSION,
                }
            }
        });
        let _ = self.rpc(init)?;
        self.initialized = true;
        // Best-effort `notifications/initialized` per MCP Streamable HTTP spec.
        let _ = self.notify(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        }));
        Ok(())
    }

    fn send(&self, payload: &Value) -> Result<ureq::http::Response<ureq::Body>> {
        let auth = format!("Bearer {}", self.token.expose_secret());
        let mut headers = vec![("Authorization", auth.as_str())];
        if let Some(tenant) = self.tenant.as_deref() {
            headers.push(("X-Greptile-Tenant", tenant));
        }
        Ok(sheprd_mcp::client::http::post(
            &self.agent,
            &self.endpoint,
            self.session_id.as_deref(),
            &headers,
            payload,
        )?)
    }
    fn notify(&mut self, payload: Value) -> Result<()> {
        self.send(&payload)?;
        Ok(())
    }
    fn rpc(&mut self, payload: Value) -> Result<Value> {
        let response = self.send(&payload)?;
        match response.status().as_u16() {
            403 => return Err(Error::Forbidden),
            429 => {
                return Err(Error::RateLimit {
                    reset: rate_limit_reset(response.headers(), Utc::now()),
                });
            }
            _ => {}
        }
        let envelope =
            sheprd_mcp::client::http::response(response, &mut self.session_id, &payload["id"])?;
        if let Some(error) = envelope.get("error") {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(-1);
            let raw = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown MCP error");
            if is_tenant_required(raw, error) {
                return Err(Error::TenantRequired);
            }
            if is_insufficient_scope(raw) {
                return Err(Error::InsufficientScope);
            }
            // Shown in flashes and banners: cleaned and capped like a tool error.
            return Err(Error::Mcp {
                code,
                message: crate::model::clean_line(raw, 240),
            });
        }
        Ok(envelope.get("result").cloned().unwrap_or(envelope))
    }
}

/// Decodes an MCP `tools/call` `result` object: handles `isError`,
/// `structuredContent`, and JSON embedded in `content[..].text`.
pub(crate) fn decode_tool_result(result: &Value) -> Result<Value> {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_error {
        let text = first_content_text(result).unwrap_or("tool call failed");
        if text.contains("tenant_required") {
            return Err(Error::TenantRequired);
        }
        if is_insufficient_scope(text) {
            return Err(Error::InsufficientScope);
        }
        return Err(Error::Mcp {
            code: -32000,
            message: crate::model::clean_line(text, 240),
        });
    }
    if let Some(structured) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return Ok(structured.clone());
    }
    if let Some(text) = first_content_text(result) {
        if text.contains("tenant_required")
            && serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
                .as_deref()
                == Some("tenant_required")
        {
            return Err(Error::TenantRequired);
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            return Ok(parsed);
        }
        return Ok(Value::String(text.to_owned()));
    }
    Ok(result.clone())
}

fn first_content_text(result: &Value) -> Option<&str> {
    result
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|entry| {
            let kind = entry.get("type").and_then(Value::as_str);
            if kind == Some("text") || kind.is_none() {
                entry.get("text").and_then(Value::as_str)
            } else {
                None
            }
        })
}

/// Whether an error is Greptile's "Insufficient scope. Required: read", sent
/// when the OAuth token was granted without the scope a tool needs.
fn is_insufficient_scope(message: &str) -> bool {
    let message = message.trim_start().to_ascii_lowercase();
    message.starts_with("insufficient scope") || message.starts_with("insufficient_scope")
}

fn is_tenant_required(message: &str, error: &Value) -> bool {
    message.to_ascii_lowercase().contains("tenant_required")
        || error
            .get("data")
            .and_then(|d| d.get("code"))
            .and_then(Value::as_str)
            == Some("tenant_required")
}
