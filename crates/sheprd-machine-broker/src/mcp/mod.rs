//! Standalone Model Context Protocol (MCP) server backed directly by
//! `sheprd-machine-broker` — no `Sheprd.app` required.
//!
//! Supports both:
//! - **stdio** (`sheprd-machine-broker mcp`) for local MCP clients such as
//!   Claude Desktop, Claude Code, Cursor, Codex, and Moltis.
//! - **Streamable HTTP** (`http` submodule) with per-client SHA-256 bearer
//!   tokens, loopback-only defaults, Origin verification, and immediate
//!   Emergency Disconnect session teardown.
//!
//! Both VM transports only forward requests through broker leases to guests.
//! The optional macOS sharing app launches a separate HTTP child with its own
//! grants and private pipes. Only that app handles host display and input.

mod desktop;
pub mod http;
mod picture;
mod tools;
mod transfer;

use crate::{backend::Backend, engine::BrokerEngine};
use serde_json::{Map, Value, json};
use sheprd_machine_broker_client::{
    Client, Error as ClientError,
    protocol::{
        ClaimTarget, ErrorCode, LeaseId, LeasePolicy, MAX_AUDIT_LIMIT, MAX_LEASE_TTL_SECONDS,
        MAX_REASON_BYTES, MAX_WAIT_SECONDS, MIN_LEASE_TTL_SECONDS, Owner, OwnerKind, Reply,
        Request, clamp_ttl,
    },
};
use sheprd_machine_protocol::{
    Done, Exec, FrameReply, Hello as AgentHello, MAX_MACHINE_TYPE_CHARS, Picture,
    Request as AgentRequest,
};
use sheprd_mcp::{Call, Handler, ServerInfo, Tool, ToolResult, UnknownTool};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

const DEFAULT_MCP_LEASE_TTL_SECONDS: u64 = 300;
const EXEC_OUTPUT_BUDGET: usize = 64 * 1024;
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Returns MCP `ServerInfo` advertised during `initialize`.
pub fn server_info() -> ServerInfo {
    ServerInfo {
        name: "sheprd-machine-broker".into(),
        title: Some("Sheprd VM Broker".into()),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

/// Transport between a [`BrokerMcpHandler`] and the underlying VM broker.
pub trait BrokerTransport {
    fn call(&mut self, request: Request) -> Result<Reply, TransportError>;
}

/// Error returned by a [`BrokerTransport`] call.
#[derive(Debug)]
pub struct TransportError {
    pub code: Option<ErrorCode>,
    pub message: String,
}

impl From<TransportError> for crate::Error {
    fn from(error: TransportError) -> Self {
        match error.code {
            Some(code) => ClientError::Broker {
                code,
                message: error.message,
            }
            .into(),
            None => Self::Internal(error.message),
        }
    }
}

impl TransportError {
    fn is_lease_lost(&self) -> bool {
        matches!(
            self.code,
            Some(ErrorCode::Preempted | ErrorCode::LeaseExpired)
        )
    }
}

/// Connects to a running `sheprd-machine-broker` over its local Unix socket.
pub struct SocketTransport {
    socket_path: PathBuf,
    client: Option<Client>,
}

impl SocketTransport {
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            client: None,
        }
    }

    fn ensure_connected(&mut self) -> Result<&mut Client, TransportError> {
        if self.client.is_none() {
            let client = Client::connect(&self.socket_path).map_err(|error| TransportError {
                code: None,
                message: format!(
                    "cannot reach machine broker at {}: {error}",
                    self.socket_path.display()
                ),
            })?;
            self.client = Some(client);
        }
        self.client.as_mut().ok_or_else(|| TransportError {
            code: None,
            message: "broker client missing".into(),
        })
    }
}

impl BrokerTransport for SocketTransport {
    fn call(&mut self, request: Request) -> Result<Reply, TransportError> {
        let result = {
            let client = self.ensure_connected()?;
            client.call(&request)
        };
        match result {
            Ok(reply) => Ok(reply),
            Err(ClientError::Broker { code, message }) => Err(TransportError {
                code: Some(code),
                message,
            }),
            Err(error) => {
                // Drop broken socket so the next call reconnects cleanly.
                self.client = None;
                Err(TransportError {
                    code: None,
                    message: error.to_string(),
                })
            }
        }
    }
}

/// Dispatches directly against an in-process [`BrokerEngine`].
pub struct InProcessTransport<B: Backend> {
    engine: Arc<BrokerEngine<B>>,
}

impl<B: Backend> InProcessTransport<B> {
    pub fn new(engine: Arc<BrokerEngine<B>>) -> Self {
        Self { engine }
    }
}

impl<B: Backend> BrokerTransport for InProcessTransport<B> {
    fn call(&mut self, request: Request) -> Result<Reply, TransportError> {
        self.engine.handle(request).map_err(|error| {
            let (code, message) = error.to_wire();
            TransportError {
                code: Some(code),
                message,
            }
        })
    }
}

/// MCP [`Handler`] exposing VM lifecycle and computer-use tools via a broker.
///
/// Tracks leases claimed during this session and automatically releases all of
/// them when the handler is dropped (client disconnect or Emergency Disconnect).
pub struct BrokerMcpHandler<T: BrokerTransport> {
    transport: T,
    owner: Owner,
    adopt_client_label: bool,
    default_ttl_seconds: u64,
    leases: HashMap<String, LeaseId>,
    scales: HashMap<String, desktop::Observation>,
}

impl<T: BrokerTransport> BrokerMcpHandler<T> {
    /// Creates a new MCP handler with the given broker `owner` identity.
    ///
    /// Non-human callers only: if `owner.kind == OwnerKind::Human` is passed,
    /// it is clamped down to `OwnerKind::Agent` so MCP clients can never
    /// escalate to human preemption privileges.
    pub fn new(
        transport: T,
        mut owner: Owner,
        adopt_client_label: bool,
        default_ttl_seconds: Option<u64>,
    ) -> Self {
        if owner.kind == OwnerKind::Human {
            owner.kind = OwnerKind::Agent;
        }
        Self {
            transport,
            owner,
            adopt_client_label,
            default_ttl_seconds: clamp_ttl(
                default_ttl_seconds.unwrap_or(DEFAULT_MCP_LEASE_TTL_SECONDS),
            ),
            leases: HashMap::new(),
            scales: HashMap::new(),
        }
    }

    /// Releases every lease still held by this MCP session (best-effort).
    pub fn release_all_leases(&mut self) {
        let leases: Vec<(String, LeaseId)> = self.leases.drain().collect();
        self.scales.clear();
        for (_machine, lease_id) in leases {
            let _ = self.transport.call(Request::Release { lease_id });
        }
    }

    fn effective_owner(&self, client_name: Option<&str>) -> Owner {
        if self.adopt_client_label
            && let Some(name) = client_name
            && let Ok(owner) = Owner::new(self.owner.id.clone(), name.to_owned(), self.owner.kind)
        {
            return owner;
        }
        self.owner.clone()
    }

    fn require_lease(&self, machine: &str) -> Result<LeaseId, String> {
        self.leases.get(machine).cloned().ok_or_else(|| {
            format!("this MCP session does not hold a lease on '{machine}'; call vm_claim first")
        })
    }

    fn call_broker_for_machine(
        &mut self,
        machine: &str,
        request: Request,
    ) -> Result<Reply, String> {
        self.machine_request(machine, request)
            .map_err(|e| e.message)
    }

    fn machine_request(
        &mut self,
        machine: &str,
        request: Request,
    ) -> Result<Reply, TransportError> {
        match self.transport.call(request) {
            Ok(reply) => Ok(reply),
            Err(error) => {
                if error.is_lease_lost() {
                    self.leases.remove(machine);
                    self.scales.remove(machine);
                }
                Err(error)
            }
        }
    }

    fn call_broker(&mut self, request: Request) -> Result<Reply, String> {
        self.transport.call(request).map_err(|error| error.message)
    }

    fn dispatch(&mut self, call: Call) -> Result<Result<ToolResult, String>, UnknownTool> {
        let client_name = call.client.as_ref().map(|info| info.name.as_str());
        let args = &call.arguments;
        match call.name.as_str() {
            "vm_list" => Ok(self.tool_list()),
            "vm_images" => Ok(self.tool_images()),
            "vm_capacity" => Ok(self.tool_capacity()),
            "vm_audit" => Ok(self.tool_audit(args)),
            "vm_claim" => Ok(self.tool_claim(args, client_name)),
            "vm_release" => Ok(self.tool_release(args)),
            "vm_start" => Ok(self.tool_start(args)),
            "vm_stop" => Ok(self.tool_stop(args)),
            "vm_suspend" => Ok(self.tool_suspend(args)),
            "vm_pause_for_human" => Ok(self.tool_pause_for_human(args)),
            "vm_snapshot" => Ok(self.tool_snapshot(args)),
            "vm_fork" => Ok(self.tool_fork(args, client_name)),
            "vm_settings" => Ok(self.settings(args, false).map_err(|e| e.to_string())),
            "vm_configure" => Ok(self.settings(args, true).map_err(|e| e.to_string())),
            "vm_frame" => Ok(self.frame(args).map_err(|e| e.to_string())),
            "vm_file_read" => Ok(self
                .transfer(transfer::Operation::ReadFile, args)
                .map_err(|e| e.to_string())),
            "vm_file_write" => Ok(self
                .transfer(transfer::Operation::WriteFile, args)
                .map_err(|e| e.to_string())),
            "vm_clipboard_read" => Ok(self
                .transfer(transfer::Operation::ReadClipboard, args)
                .map_err(|e| e.to_string())),
            "vm_clipboard_write" => Ok(self
                .transfer(transfer::Operation::WriteClipboard, args)
                .map_err(|e| e.to_string())),
            "vm_agent" => Ok(self.tool_agent(args)),
            "vm_screenshot" => Ok(self.tool_screenshot(args)),
            "vm_click" => Ok(self.tool_click(args)),
            "vm_drag" => Ok(self.tool_drag(args)),
            "vm_move" => Ok(self.tool_move(args)),
            "vm_scroll" => Ok(self.tool_scroll(args)),
            "vm_type" => Ok(self.tool_type(args)),
            "vm_key" => Ok(self.tool_key(args)),
            "vm_exec" => Ok(self.tool_exec(args)),
            "vm_wait" => Ok(self.tool_wait(args)),
            _ => Err(UnknownTool),
        }
    }

    fn tool_list(&mut self) -> Result<ToolResult, String> {
        let Reply::Status {
            machines,
            images,
            capacity,
            ..
        } = self.call_broker(Request::Status)?
        else {
            return Err("unexpected broker reply".into());
        };
        let summary = format!(
            "{} machine(s), {} image(s), slots: {}/{} in use ({} external, {} available)",
            machines.len(),
            images.len(),
            capacity.in_use,
            capacity.limit,
            capacity.other_vms,
            capacity.available,
        );
        Ok(ToolResult::structured(
            summary,
            picture::json_object(json!({
                "machines": machines,
                "images": images,
                "capacity": capacity,
                "session_leases": self.leases.keys().cloned().collect::<Vec<_>>(),
            })),
        ))
    }

    fn tool_images(&mut self) -> Result<ToolResult, String> {
        let Reply::Images { images } = self.call_broker(Request::ListImages)? else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!("{} golden image(s) available", images.len()),
            picture::json_object(json!({ "images": images })),
        ))
    }

    fn tool_capacity(&mut self) -> Result<ToolResult, String> {
        let Reply::Capacity { capacity } = self.call_broker(Request::Capacity)? else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!(
                "VM capacity: {} in use, {} external, {} available (limit {})",
                capacity.in_use, capacity.other_vms, capacity.available, capacity.limit
            ),
            picture::json_object(json!({ "capacity": capacity })),
        ))
    }

    fn tool_audit(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let since = tools::opt_u64(args, "since", 0, u64::MAX)?;
        let limit =
            tools::opt_u64(args, "limit", 1, u64::from(MAX_AUDIT_LIMIT))?.map(|value| value as u32);
        let Reply::Audit { entries } = self.call_broker(Request::Audit { since, limit })? else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!("{} audit entry(s)", entries.len()),
            picture::json_object(json!({ "entries": entries })),
        ))
    }

    fn tool_claim(
        &mut self,
        args: &Map<String, Value>,
        client_name: Option<&str>,
    ) -> Result<ToolResult, String> {
        let name = tools::opt_str(args, "name", tools::MAX_NAME_LEN)?
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let image = tools::opt_str(args, "image", tools::MAX_NAME_LEN)?
            .map(str::trim)
            .filter(|text| !text.is_empty());
        let name_prefix = tools::opt_str(args, "name_prefix", tools::MAX_NAME_LEN)?
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);

        let (target, default_disposable) = match (name, image) {
            (Some(name), None) => (
                ClaimTarget::Machine {
                    name: name.to_owned(),
                },
                false,
            ),
            (None, Some(image)) => (
                ClaimTarget::Image {
                    image: image.to_owned(),
                    name_prefix,
                },
                true,
            ),
            (Some(_), Some(_)) => {
                return Err("specify either 'name' or 'image', not both".into());
            }
            (None, None) => {
                return Err("specify either 'name' (existing VM) or 'image' (clone)".into());
            }
        };

        let ttl_seconds = tools::opt_u64(
            args,
            "ttl_seconds",
            MIN_LEASE_TTL_SECONDS,
            MAX_LEASE_TTL_SECONDS,
        )?
        .unwrap_or(self.default_ttl_seconds);
        let wait_seconds = tools::opt_u64(args, "wait_seconds", 0, MAX_WAIT_SECONDS)?.unwrap_or(0);
        let disposable = match &target {
            ClaimTarget::Machine { .. } => false,
            ClaimTarget::Image { .. } => {
                tools::opt_bool(args, "disposable")?.unwrap_or(default_disposable)
            }
        };
        let policy = LeasePolicy {
            ttl_seconds,
            wait_seconds,
            disposable,
            ..LeasePolicy::default()
        };
        let owner = self.effective_owner(client_name);

        let Reply::Claimed { lease } = self.call_broker(Request::Claim {
            target,
            owner,
            policy,
        })?
        else {
            return Err("unexpected broker reply".into());
        };
        self.leases
            .insert(lease.machine.clone(), lease.lease_id.clone());
        self.scales.remove(&lease.machine);
        let machine = lease.machine.clone();
        Ok(ToolResult::structured(
            format!(
                "Claimed VM '{machine}' (disposable={}, ttl={}s)",
                lease.disposable, lease.expires_in_seconds
            ),
            picture::json_object(json!({
                "machine": machine,
                "disposable": lease.disposable,
                "source_image": lease.source_image,
                "expires_in_seconds": lease.expires_in_seconds,
            })),
        ))
    }

    fn tool_release(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let lease_id = self.require_lease(&name)?;
        let Reply::Released { machine, deleted } =
            self.call_broker_for_machine(&name, Request::Release { lease_id })?
        else {
            return Err("unexpected broker reply".into());
        };
        self.leases.remove(&name);
        self.scales.remove(&name);
        Ok(ToolResult::structured(
            format!("Released VM '{machine}' (deleted={deleted})"),
            picture::json_object(json!({ "machine": machine, "deleted": deleted })),
        ))
    }

    fn tool_start(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let lease_id = self.require_lease(&name)?;
        let Reply::Machine { machine } =
            self.call_broker_for_machine(&name, Request::Start { lease_id })?
        else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!("Started VM '{}' ({:?})", machine.name, machine.state),
            picture::json_object(json!({ "machine": machine })),
        ))
    }

    fn tool_stop(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let force = tools::opt_bool(args, "force")?.unwrap_or(false);
        let lease_id = self.require_lease(&name)?;
        let Reply::Machine { machine } =
            self.call_broker_for_machine(&name, Request::Stop { lease_id, force })?
        else {
            return Err("unexpected broker reply".into());
        };
        self.scales.remove(&name);
        Ok(ToolResult::structured(
            format!("Stopped VM '{}' ({:?})", machine.name, machine.state),
            picture::json_object(json!({ "machine": machine })),
        ))
    }

    fn tool_suspend(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let lease_id = self.require_lease(&name)?;
        let Reply::Machine { machine } =
            self.call_broker_for_machine(&name, Request::Suspend { lease_id })?
        else {
            return Err("unexpected broker reply".into());
        };
        self.scales.remove(&name);
        Ok(ToolResult::structured(
            format!("Suspended VM '{}' (saved={})", machine.name, machine.saved),
            picture::json_object(json!({ "machine": machine })),
        ))
    }

    fn tool_pause_for_human(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let reason = tools::req_str(args, "reason", MAX_REASON_BYTES)?.to_owned();
        let lease_id = self.require_lease(&name)?;
        let Reply::PausedForHuman { lease } =
            self.call_broker_for_machine(&name, Request::PauseForHuman { lease_id, reason })?
        else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!(
                "Paused VM '{}' for human assistance: {}",
                lease.machine,
                lease.paused_for_human.as_deref().unwrap_or("")
            ),
            picture::json_object(json!({
                "machine": lease.machine,
                "paused_for_human": lease.paused_for_human,
            })),
        ))
    }

    fn tool_snapshot(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let image = tools::req_str(args, "image", tools::MAX_NAME_LEN)?.to_owned();
        let lease_id = self.require_lease(&name)?;
        let Reply::Image { image } =
            self.call_broker_for_machine(&name, Request::Snapshot { lease_id, image })?
        else {
            return Err("unexpected broker reply".into());
        };
        Ok(ToolResult::structured(
            format!("Saved snapshot image '{}'", image.name),
            picture::json_object(json!({ "image": image })),
        ))
    }

    fn tool_fork(
        &mut self,
        args: &Map<String, Value>,
        client_name: Option<&str>,
    ) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let new_name = tools::req_str(args, "new_name", tools::MAX_NAME_LEN)?.to_owned();
        let ttl_seconds = tools::opt_u64(
            args,
            "ttl_seconds",
            MIN_LEASE_TTL_SECONDS,
            MAX_LEASE_TTL_SECONDS,
        )?;
        let lease_id = self.require_lease(&name)?;
        let owner = self.effective_owner(client_name);
        let Reply::Claimed { lease } = self.call_broker_for_machine(
            &name,
            Request::Fork {
                lease_id,
                name: new_name,
                owner,
                ttl_seconds,
            },
        )?
        else {
            return Err("unexpected broker reply".into());
        };
        self.leases
            .insert(lease.machine.clone(), lease.lease_id.clone());
        Ok(ToolResult::structured(
            format!("Forked '{name}' into '{}' and claimed it", lease.machine),
            picture::json_object(json!({
                "machine": lease.machine,
                "expires_in_seconds": lease.expires_in_seconds,
            })),
        ))
    }

    fn tool_agent(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let payload = self.send_agent(&name, AgentRequest::Hello)?;
        let hello: AgentHello =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        let (accessibility, screen_recording) = hello.permissions();
        Ok(ToolResult::structured(
            format!(
                "Agent ready in '{name}': {}x{} (scale {}), accessibility={accessibility}, screen_recording={screen_recording}",
                hello.width, hello.height, hello.scale
            ),
            picture::json_object(json!({
                "name": name,
                "version": hello.version,
                "width": hello.width,
                "height": hello.height,
                "scale": hello.scale,
                "accessibility": accessibility,
                "screen_recording": screen_recording,
            })),
        ))
    }

    fn tool_screenshot(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let payload = self.send_agent(&name, AgentRequest::Screenshot)?;
        let pic: Picture =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        let png = pic.decode_png().map_err(|error| error.to_string())?;
        let encoded = picture::encode_screenshot(&name, &png)?;
        self.scales.insert(
            name,
            desktop::Observation {
                scale: encoded.click_scale,
                hash: None,
            },
        );
        Ok(encoded.result)
    }

    fn tool_click(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let raw_x = tools::req_u64(args, "x", 0, tools::MAX_COORDINATE)? as u32;
        let raw_y = tools::req_u64(args, "y", 0, tools::MAX_COORDINATE)? as u32;
        let button = tools::opt_button(args)?;
        let count = tools::opt_u64(args, "count", 1, 3)?.unwrap_or(1) as u8;
        let scale = self.scales.get(&name).map(|image| image.scale);
        let x = picture::scale_coordinate(raw_x, scale);
        let y = picture::scale_coordinate(raw_y, scale);
        let payload = self.send_agent(
            &name,
            AgentRequest::Click {
                x,
                y,
                button,
                count,
            },
        )?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Clicked ({x}, {y}) in '{name}'"),
            picture::json_object(json!({ "name": name, "x": x, "y": y, "count": count })),
        ))
    }

    fn tool_drag(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let scale = self.scales.get(&name).map(|image| image.scale);
        let from_x = picture::scale_coordinate(
            tools::req_u64(args, "from_x", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let from_y = picture::scale_coordinate(
            tools::req_u64(args, "from_y", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let to_x = picture::scale_coordinate(
            tools::req_u64(args, "to_x", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let to_y = picture::scale_coordinate(
            tools::req_u64(args, "to_y", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let button = tools::opt_button(args)?;
        let payload = self.send_agent(
            &name,
            AgentRequest::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
                button,
            },
        )?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Dragged ({from_x}, {from_y}) -> ({to_x}, {to_y}) in '{name}'"),
            picture::json_object(json!({
                "name": name,
                "from_x": from_x,
                "from_y": from_y,
                "to_x": to_x,
                "to_y": to_y,
            })),
        ))
    }

    fn tool_move(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let scale = self.scales.get(&name).map(|image| image.scale);
        let x = picture::scale_coordinate(
            tools::req_u64(args, "x", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let y = picture::scale_coordinate(
            tools::req_u64(args, "y", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let payload = self.send_agent(&name, AgentRequest::Move { x, y })?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Moved pointer to ({x}, {y}) in '{name}'"),
            picture::json_object(json!({ "name": name, "x": x, "y": y })),
        ))
    }

    fn tool_scroll(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let scale = self.scales.get(&name).map(|image| image.scale);
        let x = picture::scale_coordinate(
            tools::req_u64(args, "x", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let y = picture::scale_coordinate(
            tools::req_u64(args, "y", 0, tools::MAX_COORDINATE)? as u32,
            scale,
        );
        let delta_x = tools::opt_i64(
            args,
            "delta_x",
            -tools::MAX_SCROLL_DELTA,
            tools::MAX_SCROLL_DELTA,
        )?
        .unwrap_or(0) as i32;
        let delta_y = tools::opt_i64(
            args,
            "delta_y",
            -tools::MAX_SCROLL_DELTA,
            tools::MAX_SCROLL_DELTA,
        )?
        .ok_or_else(|| "missing integer parameter 'delta_y'".to_owned())?
            as i32;
        if delta_x == 0 && delta_y == 0 {
            return Err("delta_x and delta_y cannot both be zero".into());
        }
        let payload = self.send_agent(
            &name,
            AgentRequest::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            },
        )?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Scrolled ({delta_x}, {delta_y}) at ({x}, {y}) in '{name}'"),
            picture::json_object(json!({
                "name": name,
                "x": x,
                "y": y,
                "delta_x": delta_x,
                "delta_y": delta_y,
            })),
        ))
    }

    fn tool_type(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let text = tools::req_str(args, "text", MAX_MACHINE_TYPE_CHARS * 4)?.to_owned();
        let chars = text.chars().count();
        if chars > MAX_MACHINE_TYPE_CHARS {
            return Err(format!(
                "parameter 'text' exceeds {MAX_MACHINE_TYPE_CHARS} characters"
            ));
        }
        let payload = self.send_agent(&name, AgentRequest::Type { text })?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Typed {chars} character(s) in '{name}'"),
            picture::json_object(json!({ "name": name, "characters": chars })),
        ))
    }

    fn tool_key(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let spec = tools::req_str(args, "key", tools::MAX_KEY_LEN)?;
        let (key, modifiers) = tools::parse_key_combination(spec)?;
        let payload = self.send_agent(&name, AgentRequest::Key { key, modifiers })?;
        let Done {} =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        Ok(ToolResult::structured(
            format!("Pressed '{spec}' in '{name}'"),
            picture::json_object(json!({ "name": name, "key": spec })),
        ))
    }

    fn tool_exec(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let command = tools::req_command(args)?;
        let cwd = tools::opt_str(args, "cwd", tools::MAX_ARG_LEN)?.map(str::to_owned);
        let timeout_secs =
            tools::opt_u64(args, "timeout_seconds", 1, tools::MAX_EXEC_TIMEOUT_SECS)?
                .unwrap_or(tools::DEFAULT_EXEC_TIMEOUT_SECS);
        let payload = self.send_agent(
            &name,
            AgentRequest::Exec {
                argv: command,
                cwd,
                timeout_ms: timeout_secs.saturating_mul(1000),
            },
        )?;
        let mut exec: Exec =
            sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
        exec.limit_output(EXEC_OUTPUT_BUDGET, EXEC_OUTPUT_BUDGET);
        let summary = format!(
            "Command in '{name}' exited with status {:?} (timed_out={}, truncated={})",
            exec.status, exec.timed_out, exec.truncated
        );
        Ok(ToolResult::structured(
            summary,
            picture::json_object(json!({
                "name": name,
                "status": exec.status,
                "stdout": exec.stdout,
                "stderr": exec.stderr,
                "truncated": exec.truncated,
                "timed_out": exec.timed_out,
            })),
        ))
    }

    fn tool_wait(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let timeout_secs =
            tools::opt_u64(args, "timeout_seconds", 1, tools::MAX_WAIT_TIMEOUT_SECS)?
                .unwrap_or(tools::DEFAULT_WAIT_TIMEOUT_SECS);
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut previous_hash: Option<String> = None;
        let mut settled = false;
        loop {
            let payload = self.send_agent(
                &name,
                AgentRequest::Frame {
                    width: 320,
                    quality: 30,
                    since: previous_hash.clone(),
                },
            )?;
            let frame: FrameReply =
                sheprd_machine_protocol::parse_value(payload).map_err(|error| error.to_string())?;
            if previous_hash.as_deref() == Some(frame.hash.as_str()) {
                settled = true;
                break;
            }
            previous_hash = Some(frame.hash);
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            thread::sleep(WAIT_POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
        }
        Ok(ToolResult::structured(
            if settled {
                format!("Screen of '{name}' settled")
            } else {
                format!("Timed out after {timeout_secs}s waiting for '{name}' to settle")
            },
            picture::json_object(json!({
                "name": name,
                "settled": settled,
                "hash": previous_hash,
            })),
        ))
    }

    fn send_agent(&mut self, machine: &str, request: AgentRequest) -> Result<Value, String> {
        self.guest_request(machine, request)
            .map_err(|error| error.to_string())
    }
}

impl<T: BrokerTransport> Drop for BrokerMcpHandler<T> {
    fn drop(&mut self) {
        self.release_all_leases();
    }
}

impl<T: BrokerTransport> Handler for BrokerMcpHandler<T> {
    fn instructions(&mut self) -> Option<String> {
        Some(
            "Controls isolated macOS/Linux virtual machines via sheprd-machine-broker. \
             Host desktop control is impossible by construction. Call vm_list or vm_images first, \
             acquire an exclusive driver lease with vm_claim (named VM or disposable image clone), \
             boot with vm_start if stopped, inspect with vm_screenshot, and release with vm_release when done. \
             Use vm_frame for incremental observations. Use vm_pause_for_human before login or 2FA. A paused lease cannot observe or control the guest."
                .into(),
        )
    }

    fn tools(&mut self) -> Vec<Tool> {
        tools::catalog()
    }

    fn call(&mut self, call: Call) -> Result<ToolResult, UnknownTool> {
        match self.dispatch(call)? {
            Ok(result) => Ok(result),
            Err(message) => Ok(ToolResult::error(message)),
        }
    }
}

/// Runs the standalone stdio MCP server against a broker transport.
pub fn serve_stdio<R, W, T>(
    input: R,
    output: W,
    handler: BrokerMcpHandler<T>,
) -> sheprd_mcp::Result<()>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
    T: BrokerTransport,
{
    sheprd_mcp::serve(server_info(), input, output, handler)
}

#[cfg(test)]
mod tests;
