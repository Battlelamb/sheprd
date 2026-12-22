//! Optional foreground host-sharing endpoint. Only an explicitly launched
//! companion can answer these requests via its private child pipes. The VM
//! service doesn't open this endpoint, own desktop permissions or issue grants.
use super::super::{BrokerMcpHandler, BrokerTransport, TransportError, tools};
use crate::{Error, Result};
use serde_json::{Value, json};
use sheprd_machine_broker_client::protocol::{LeaseId, Owner, Reply, Request};
use sheprd_machine_protocol::Request as Input;
use sheprd_mcp::{Annotations, Call, Handler, Tool, ToolResult, UnknownTool};
use std::{
    io::Write,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

pub(super) struct Bridge {
    // An immutable subset of the grant IDs. Raw credentials never go in argv.
    #[cfg(target_os = "macos")]
    pub(super) tls: Arc<rustls::ServerConfig>,
    control_ids: Vec<String>,
    replies: Mutex<mpsc::Receiver<Value>>,
}

impl Bridge {
    fn exchange(&self, token: &str, session: &str, action: Value) -> Result<Value> {
        // Never queue old clicks behind an outstanding capture.
        let replies = self
            .replies
            .try_lock()
            .map_err(|_| Error::Busy("Host busy, retry after the current action".into()))?;
        let message = json!({"tokenID":token,"session":session,"action":action});
        let mut out = std::io::stdout().lock();
        writeln!(out, "{message}")?;
        out.flush()?;
        // A timeout invalidates the entire pipe. Never consume a late reply
        // as another session's picture or approval.
        let Ok(reply) = replies.recv_timeout(Duration::from_secs(8)) else {
            std::process::exit(1);
        };
        if reply["ok"] != true {
            return Err(Error::Unauthorized(
                reply["message"]
                    .as_str()
                    .unwrap_or("Host access denied")
                    .into(),
            ));
        }
        Ok(reply)
    }
}

/// Private child mode. The foreground helper owns both ends of the session
/// lifetime. A closed input pipe shuts the listener down.
#[cfg(target_os = "macos")]
pub fn run(tokens: std::path::PathBuf, grants: &[String]) -> Result<()> {
    use std::io::BufRead;
    let (auth, control_ids) = super::Credentials::host(&tokens, grants)?;
    let (tx, rx) = mpsc::sync_channel(1);
    let bridge = Arc::new(Bridge {
        tls: super::identity::load(std::path::Path::new(&grants[1]))?.tls,
        replies: Mutex::new(rx),
        control_ids,
    });
    let _server = super::serve_endpoint(
        super::HttpMcpConfig::loopback(7476),
        Arc::new(crate::BrokerEngine::new(crate::HostBackend::new())),
        Arc::new(auth),
        Some(bridge),
    )?;
    println!("{{\"ready\":true}}");
    std::io::stdout().flush()?;
    let mut input = std::io::stdin().lock();
    loop {
        let mut line = Vec::new();
        let size = std::io::Read::take(&mut input, 2 * 1024 * 1024).read_until(b'\n', &mut line)?;
        if size == 0 {
            break;
        }
        if line.last() != Some(&b'\n') {
            return Err(Error::InvalidRequest("oversized host reply".into()));
        }
        let value = serde_json::from_slice(&line)
            .map_err(|_| Error::InvalidRequest("invalid host reply".into()))?;
        tx.try_send(value)
            .map_err(|_| Error::InvalidRequest("unexpected host reply".into()))?;
    }
    Ok(())
}

struct Control {
    bridge: Arc<Bridge>,
    token: String,
    session: String,
}
impl Control {
    fn send(&self, action: Value) -> Result<Value> {
        self.bridge.exchange(&self.token, &self.session, action)
    }
}

impl BrokerTransport for Control {
    fn call(&mut self, request: Request) -> std::result::Result<Reply, TransportError> {
        let denied = || TransportError {
            code: None,
            message: "Unavailable on a shared Mac".into(),
        };
        match request {
            Request::Agent { request, .. }
                if matches!(
                    request,
                    Input::Frame { .. }
                        | Input::Click { .. }
                        | Input::Drag { .. }
                        | Input::Move { .. }
                        | Input::Scroll { .. }
                        | Input::Key { .. }
                        | Input::Type { .. }
                ) =>
            {
                let payload = self.send(json!(request)).map_err(|e| TransportError {
                    code: None,
                    message: e.to_string(),
                })?;
                Ok(Reply::Agent { payload })
            }
            Request::Release { .. } => {
                self.send(json!({"op":"release"}))
                    .map_err(|e| TransportError {
                        code: None,
                        message: e.to_string(),
                    })?;
                Ok(Reply::Released {
                    machine: "host".into(),
                    deleted: false,
                })
            }
            _ => Err(denied()),
        }
    }
}

pub(super) struct Session {
    control: bool,
    approved: bool,
    controls: BrokerMcpHandler<Control>,
}

impl Session {
    pub(super) fn new(bridge: Arc<Bridge>, token: String, session: String, owner: Owner) -> Self {
        Self {
            control: bridge.control_ids.contains(&token),
            approved: false,
            controls: BrokerMcpHandler::new(
                Control {
                    bridge,
                    token,
                    session,
                },
                owner,
                false,
                None,
            ),
        }
    }
    pub(super) fn release(&mut self) {
        self.approved = false;
        self.controls.release_all_leases()
    }
}

// Map only the shared keyboard, pointer and observation operations. Never
// interpret a caller-supplied VM name as a destination on the host.
const OPERATIONS: &[(&str, &str)] = &[
    ("host_screenshot", "vm_frame"),
    ("host_click", "vm_click"),
    ("host_move", "vm_move"),
    ("host_drag", "vm_drag"),
    ("host_scroll", "vm_scroll"),
    ("host_key", "vm_key"),
    ("host_type", "vm_type"),
];

impl Handler for Session {
    fn instructions(&mut self) -> Option<String> {
        Some("This is a real shared Mac. Call host_request and wait for active status, then host_screenshot before input. After five idle minutes request access again and refresh the screenshot. Respect the authorized task and stop on human takeover. Call host_release when done.".into())
    }

    fn tools(&mut self) -> Vec<Tool> {
        let mut result = Vec::new();
        for (name, description) in [
            (
                "host_request",
                "Request or check this session's access to the Mac. If pending wait for approval before calling again.",
            ),
            ("host_release", "Release this session's Mac access."),
        ] {
            result.push(Tool {
                name: name.into(),
                title: None,
                description: description.into(),
                input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
                annotations: Some(Annotations {
                    read_only_hint: false,
                    destructive_hint: false,
                    idempotent_hint: true,
                    open_world_hint: false,
                }),
            });
        }
        for mut tool in tools::catalog() {
            let Some(&(host, _)) = OPERATIONS.iter().find(|(_, vm)| *vm == tool.name) else {
                continue;
            };
            if !self.control && host != "host_screenshot" {
                continue;
            }
            tool.name = host.into();
            tool.title = None;
            if let Some(properties) = tool.input_schema["properties"].as_object_mut() {
                properties.remove("name");
                if let Some(text) = properties.get_mut("text") {
                    text["maxLength"] = 128.into();
                }
            }
            if let Some(required) = tool.input_schema["required"].as_array_mut() {
                required.retain(|s| s != "name")
            }
            tool.description = if host == "host_screenshot" {
                "Capture the shared Mac's main display as JPEG. Use its pixel coordinates for pointer actions. Pass since for unchanged frames.".into()
            } else {
                tool.description
                    .replace("vm_screenshot or vm_frame", "host_screenshot")
                    .replace("guest", "host")
                    .replace("VM", "Mac")
                    .replace("vm_claim", "host_request")
                    .replace("4096", "128")
            };
            if let Some(hints) = &mut tool.annotations {
                hints.open_world_hint = true;
                hints.destructive_hint = !hints.read_only_hint;
            }
            result.push(tool);
        }
        result
    }

    fn call(&mut self, mut call: Call) -> std::result::Result<ToolResult, UnknownTool> {
        if call.arguments.contains_key("name") {
            return Ok(ToolResult::error("Host tools do not accept VM names"));
        }
        match call.name.as_str() {
            "host_request" => {
                let response = self.controls.transport.send(json!({"op":"request"}));
                let status = match response {
                    Ok(reply) if reply["status"] == "active" => "active",
                    Ok(reply) if reply["status"] == "pending" => "pending",
                    Ok(_) => return Ok(ToolResult::error("Host denied access")),
                    Err(e) => return Ok(ToolResult::error(e.to_string())),
                };
                self.approved = status == "active";
                self.controls.scales.clear();
                self.controls.leases.insert(
                    "host".into(),
                    LeaseId::new(self.controls.transport.session.clone()),
                );
                return Ok(ToolResult::text(status));
            }
            "host_release" => {
                self.approved = false;
                self.controls.scales.clear();
                if self.controls.leases.contains_key("host") {
                    if let Err(error) = self.controls.transport.send(json!({"op":"release"})) {
                        return Ok(ToolResult::error(error.to_string()));
                    }
                    self.controls.leases.remove("host");
                }
                return Ok(ToolResult::text("Mac session released"));
            }
            name => {
                let Some(&(_, vm)) = OPERATIONS.iter().find(|(host, _)| *host == name) else {
                    return Err(UnknownTool);
                };
                if !self.control && vm != "vm_frame" {
                    return Err(UnknownTool);
                }
                if !self.approved {
                    return Ok(ToolResult::error(
                        "Call host_request and wait for approval first",
                    ));
                }
                if vm != "vm_frame" && !self.controls.scales.contains_key("host") {
                    return Ok(ToolResult::error("Call host_screenshot before input"));
                }
                if vm == "vm_type"
                    && call
                        .arguments
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.encode_utf16().count() > 128)
                {
                    return Ok(ToolResult::error("At most 128 UTF-16 units per call"));
                }
                call.name = vm.into();
            }
        }
        call.arguments.insert("name".into(), json!("host"));
        self.controls.call(call)
    }
}
