//! MCP tool catalog and typed argument parsing for `sheprd-machine-broker`.

use serde_json::{Map, Value, json};
use sheprd_machine_broker_client::protocol::{
    MAX_AUDIT_LIMIT, MAX_LEASE_TTL_SECONDS, MAX_OWNER_BYTES, MAX_REASON_BYTES, MAX_WAIT_SECONDS,
    MIN_LEASE_TTL_SECONDS, OwnerContext,
};
use sheprd_machine_protocol::{
    MAX_MACHINE_SCROLL_DELTA, MAX_MACHINE_TYPE_CHARS, MachineButton, MachineModifier,
};
use sheprd_mcp::{Annotations, Tool};

pub(super) const MAX_NAME_LEN: usize = 64;
pub(super) const MAX_COORDINATE: u64 = 16_384;
pub(super) const MAX_SCROLL_DELTA: i64 = MAX_MACHINE_SCROLL_DELTA as i64;
pub(super) const MAX_ARGS: usize = 128;
pub(super) const MAX_ARG_LEN: usize = 4096;
pub(super) const MAX_KEY_LEN: usize = 64;
pub(super) const DEFAULT_EXEC_TIMEOUT_SECS: u64 = 120;
pub(super) const MAX_EXEC_TIMEOUT_SECS: u64 = 600;
pub(super) const DEFAULT_WAIT_TIMEOUT_SECS: u64 = 10;
pub(super) const MAX_WAIT_TIMEOUT_SECS: u64 = 120;

/// Returns the full list of VM broker MCP tools.
pub(super) fn catalog() -> Vec<Tool> {
    vec![
        tool(
            "vm_agent",
            "Check VM guest agent status",
            "Queries Sheprd Agent inside a claimed running VM: screen size, pixel scale, and guest Accessibility/Screen Recording permissions.",
            Effect::Read,
            json!({ "name": name_prop("Name of the claimed VM.") }),
            &["name"],
        ),
        tool(
            "vm_audit",
            "Read broker audit log",
            "Returns recent secret-free lease, lifecycle, and guest-action audit entries from the VM broker.",
            Effect::Read,
            json!({
                "since": int_prop("Only entries with seq > since.", 0, u64::MAX),
                "limit": int_prop("Maximum entries to return (default 50).", 1, u64::from(MAX_AUDIT_LIMIT)),
            }),
            &[],
        ),
        tool(
            "vm_capacity",
            "Check VM host slot capacity",
            "Shows how many VM slots are in use (managed and external such as Tart), how many are free, and the host limit (2 macOS VMs per Mac).",
            Effect::Read,
            json!({}),
            &[],
        ),
        tool(
            "vm_claim",
            "Claim a VM or spawn a disposable clone",
            "Acquires an exclusive driver lease on an existing named VM (`name`) OR clones a golden image (`image`) into a fresh VM. Only one driver may control a VM at a time; human take_over preempts agents. Leases are released automatically when this MCP session closes.",
            Effect::Write,
            json!({
                "name": name_prop("Existing VM name to claim (mutually exclusive with image)."),
                "image": name_prop("Golden image name to clone and claim (mutually exclusive with name)."),
                "name_prefix": name_prop("Optional name prefix when cloning from an image."),
                "disposable": { "type": "boolean", "description": "When cloning from an image, delete the clone automatically on release (default true for images)." },
                "project": label_prop("Name of the repository or project you are working in, shown to the person beside your name. A name, not a path."),
                "worktree": label_prop("Name of the Git worktree or branch you are working in, given with project. A name, not a path."),
                "ttl_seconds": int_prop("Lease lifetime in seconds (renewed on each call).", MIN_LEASE_TTL_SECONDS, MAX_LEASE_TTL_SECONDS),
                "wait_seconds": int_prop("Seconds to wait in the priority queue if busy (default 0).", 0, MAX_WAIT_SECONDS),
            }),
            &[],
        ),
        tool(
            "vm_click",
            "Click inside a VM",
            "Clicks at (x, y) in the coordinates of this session's last vm_screenshot or vm_frame (auto-scaled to guest pixels). Requires an active driver lease from vm_claim.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM name."),
                "x": int_prop("X coordinate from the left edge.", 0, MAX_COORDINATE),
                "y": int_prop("Y coordinate from the top edge.", 0, MAX_COORDINATE),
                "button": { "type": "string", "enum": ["left", "right"], "description": "Mouse button (default left)." },
                "count": int_prop("1=click, 2=double-click, 3=triple-click (default 1).", 1, 3),
            }),
            &["name", "x", "y"],
        ),
        tool(
            "vm_clipboard_read",
            "Read guest clipboard",
            "Return up to 24 KiB of UTF-8 text from the claimed guest clipboard. Requires guest exec, Perl and pbpaste or wl-paste.",
            Effect::Read,
            json!({ "name": name_prop("Claimed VM.") }),
            &["name"],
        ),
        tool(
            "vm_clipboard_write",
            "Set guest clipboard",
            "Replace guest clipboard text (up to 24 KiB). Requires guest exec, Perl and pbcopy or wl-copy.",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM."),
                "text": str_prop("UTF-8 text.", super::transfer::TEXT),
            }),
            &["name", "text"],
        ),
        tool(
            "vm_configure",
            "Configure a VM",
            "Patch CPU count, memory or display for the next cold boot. A saved session keeps its original configuration. Requires a driver lease.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM."),
                "cpus": int_prop("CPU count.", 2, u16::MAX.into()),
                "memory_gib": int_prop("RAM in GiB.", 2, u16::MAX.into()),
                "display": str_prop("fit or WIDTHxHEIGHT in pixels.", 32),
            }),
            &["name"],
        ),
        tool(
            "vm_drag",
            "Drag inside a VM",
            "Presses and drags from (from_x, from_y) to (to_x, to_y) in last vm_screenshot or vm_frame coordinates. Requires an active driver lease.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM name."),
                "from_x": int_prop("Start X.", 0, MAX_COORDINATE),
                "from_y": int_prop("Start Y.", 0, MAX_COORDINATE),
                "to_x": int_prop("End X.", 0, MAX_COORDINATE),
                "to_y": int_prop("End Y.", 0, MAX_COORDINATE),
                "button": { "type": "string", "enum": ["left", "right"], "description": "Mouse button (default left)." },
            }),
            &["name", "from_x", "from_y", "to_x", "to_y"],
        ),
        tool(
            "vm_exec",
            "Run a command inside a VM",
            "Executes a program inside the guest VM as the logged-in guest user (never on the host) and returns exit status, stdout, and stderr. Requires an active driver lease.",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM name."),
                "command": {
                    "type": "array",
                    "items": { "type": "string", "maxLength": MAX_ARG_LEN },
                    "minItems": 1,
                    "maxItems": MAX_ARGS,
                    "description": "Executable and arguments (not shell-expanded; use [\"/bin/sh\", \"-c\", \"...\"] for a shell).",
                },
                "cwd": str_prop("Optional working directory inside the guest.", MAX_ARG_LEN),
                "timeout_seconds": int_prop("Maximum runtime in seconds (default 120).", 1, MAX_EXEC_TIMEOUT_SECS),
            }),
            &["name", "command"],
        ),
        tool(
            "vm_file_read",
            "Read a guest file",
            "Read up to 48 KiB at a byte offset as base64. Repeat with next_offset until eof. Requires guest exec and Perl.",
            Effect::Read,
            json!({
                "name": name_prop("Claimed VM."),
                "path": str_prop("Absolute guest file path.", MAX_ARG_LEN),
                "offset": int_prop("Byte offset, default 0.", 0, super::transfer::MAX_OFFSET),
            }),
            &["name", "path"],
        ),
        tool(
            "vm_file_write",
            "Create or extend a guest file",
            "Write up to 48 KiB of base64-decoded bytes. Offset zero creates a new file. Positive offsets append only at the exact current length. Requires guest exec and Perl.",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM."),
                "path": str_prop("Absolute guest file path.", MAX_ARG_LEN),
                "offset": int_prop("Expected length in bytes, default 0.", 0, super::transfer::MAX_OFFSET),
                "data": str_prop("Standard base64.", super::transfer::ENCODED_CHUNK),
            }),
            &["name", "path", "data"],
        ),
        tool(
            "vm_fork",
            "Fork a stopped VM",
            "Forks a stopped claimed VM into a new named VM copy and acquires a driver lease on the fork.",
            Effect::Write,
            json!({
                "name": name_prop("Source claimed VM name (must be stopped)."),
                "new_name": name_prop("Destination name for the forked VM."),
                "ttl_seconds": int_prop("Lease lifetime for the forked VM.", MIN_LEASE_TTL_SECONDS, MAX_LEASE_TTL_SECONDS),
            }),
            &["name", "new_name"],
        ),
        tool(
            "vm_frame",
            "Watch a VM",
            "Get a bounded JPEG from the claimed guest. Pass the previous hash as since to skip identical frames. Coordinates use this frame. HTTP viewers can stream GET /mcp/watch with the same bearer, Mcp-Session-Id and X-Sheprd-Machine headers.",
            Effect::Read,
            json!({
                "name": name_prop("Claimed VM."),
                "since": str_prop("Previous frame hash.", 128),
            }),
            &["name"],
        ),
        tool(
            "vm_images",
            "List golden VM images",
            "Lists reusable golden VM images available for copy-on-write cloning via vm_claim.",
            Effect::Read,
            json!({}),
            &[],
        ),
        tool(
            "vm_key",
            "Press a key combination inside a VM",
            "Presses a key with optional modifiers inside the guest VM, e.g. return, escape, tab, cmd+c, cmd+shift+4 (modifiers: cmd, shift, option, control, fn). Requires an active driver lease.",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM name."),
                "key": str_prop("Key combination such as return or cmd+q.", MAX_KEY_LEN),
            }),
            &["name", "key"],
        ),
        tool(
            "vm_list",
            "List virtual machines",
            "Lists all VMs known to the broker with their state, active driver lease, paused-for-human prompts, and watcher count.",
            Effect::Read,
            json!({}),
            &[],
        ),
        tool(
            "vm_move",
            "Move pointer inside a VM",
            "Moves the guest mouse pointer to (x, y) in last vm_screenshot or vm_frame coordinates without clicking. Requires an active driver lease.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM name."),
                "x": int_prop("X coordinate from the left edge.", 0, MAX_COORDINATE),
                "y": int_prop("Y coordinate from the top edge.", 0, MAX_COORDINATE),
            }),
            &["name", "x", "y"],
        ),
        tool(
            "vm_pause_for_human",
            "Ask a human to take over a VM",
            "Flags the claimed VM in the macOS menu bar with a reason (for example login or 2FA) so a human can take over and complete a manual step.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM name."),
                "reason": str_prop("Short description of what the human needs to do.", MAX_REASON_BYTES),
            }),
            &["name", "reason"],
        ),
        tool(
            "vm_release",
            "Release a VM lease",
            "Ends this session's driver lease on a VM. Disposable image clones are stopped and deleted automatically.",
            Effect::Write,
            json!({ "name": name_prop("Claimed VM name to release.") }),
            &["name"],
        ),
        tool(
            "vm_screenshot",
            "Capture a VM screenshot",
            "Returns a scaled JPEG image of the claimed running VM's screen along with width, height, full screen size, and click_scale. Never captures the host screen.",
            Effect::Read,
            json!({ "name": name_prop("Claimed VM name.") }),
            &["name"],
        ),
        tool(
            "vm_scroll",
            "Scroll inside a VM",
            "Scrolls the wheel at (x, y) in last vm_screenshot or vm_frame coordinates. Positive delta_y scrolls down; negative scrolls up. Requires an active driver lease.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed VM name."),
                "x": int_prop("X coordinate.", 0, MAX_COORDINATE),
                "y": int_prop("Y coordinate.", 0, MAX_COORDINATE),
                "delta_x": signed_prop("Horizontal scroll delta (default 0).", -MAX_SCROLL_DELTA, MAX_SCROLL_DELTA),
                "delta_y": signed_prop("Vertical scroll delta (positive down, negative up).", -MAX_SCROLL_DELTA, MAX_SCROLL_DELTA),
            }),
            &["name", "x", "y", "delta_y"],
        ),
        tool(
            "vm_settings",
            "Read VM settings",
            "Read CPU count, RAM and display for the claimed VM's next cold boot.",
            Effect::Read,
            json!({ "name": name_prop("Claimed VM.") }),
            &["name"],
        ),
        tool(
            "vm_snapshot",
            "Snapshot a stopped VM as a golden image",
            "Saves a stopped claimed VM as a named golden image for future copy-on-write clones.",
            Effect::Write,
            json!({
                "name": name_prop("Claimed stopped VM name."),
                "image": name_prop("Destination golden image name."),
            }),
            &["name", "image"],
        ),
        tool(
            "vm_start",
            "Start a claimed VM",
            "Boots or resumes a VM claimed by this session, respecting the host VM slot cap.",
            Effect::Write,
            json!({ "name": name_prop("Claimed VM name.") }),
            &["name"],
        ),
        tool(
            "vm_stop",
            "Stop a claimed VM",
            "Stops a running VM claimed by this session (graceful shutdown by default, or force power-off).",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM name."),
                "force": { "type": "boolean", "description": "Force immediate power-off instead of graceful shutdown (default false)." },
            }),
            &["name"],
        ),
        tool(
            "vm_suspend",
            "Suspend a claimed VM",
            "Saves the claimed VM's memory state to disk and pauses it so it can resume later.",
            Effect::Write,
            json!({ "name": name_prop("Claimed VM name.") }),
            &["name"],
        ),
        tool(
            "vm_type",
            "Type text inside a VM",
            "Types Unicode text into the focused element inside the guest VM (use vm_key for return, tab, and shortcuts). Requires an active driver lease.",
            Effect::Destructive,
            json!({
                "name": name_prop("Claimed VM name."),
                "text": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": MAX_MACHINE_TYPE_CHARS,
                    "description": "Text to type (at most 4096 characters).",
                },
            }),
            &["name", "text"],
        ),
        tool(
            "vm_wait",
            "Wait for a VM's screen to settle",
            "Polls guest frames until two consecutive screen frames match (or timeout_seconds elapses). While a person has the VM paused, waits for them to hand it back first; the result says paused if they have not. Requires an active driver lease.",
            Effect::Read,
            json!({
                "name": name_prop("Claimed VM name."),
                "timeout_seconds": int_prop("Maximum seconds to wait (default 10).", 1, MAX_WAIT_TIMEOUT_SECS),
            }),
            &["name"],
        ),
    ]
}

#[derive(Clone, Copy)]
enum Effect {
    Read,
    Write,
    Destructive,
}

fn tool(
    name: &'static str,
    title: &'static str,
    description: &'static str,
    effect: Effect,
    properties: Value,
    required: &'static [&'static str],
) -> Tool {
    let annotations = match effect {
        Effect::Read => Annotations {
            read_only_hint: true,
            destructive_hint: false,
            idempotent_hint: true,
            open_world_hint: false,
        },
        Effect::Write => Annotations {
            read_only_hint: false,
            destructive_hint: false,
            idempotent_hint: false,
            open_world_hint: false,
        },
        Effect::Destructive => Annotations {
            read_only_hint: false,
            destructive_hint: true,
            idempotent_hint: false,
            open_world_hint: false,
        },
    };
    Tool {
        name: name.into(),
        title: Some(title.into()),
        description: description.into(),
        input_schema: json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }),
        annotations: Some(annotations),
    }
}

fn name_prop(description: &'static str) -> Value {
    str_prop(description, MAX_NAME_LEN)
}

/// A name shown to the person, as long as the broker's owner fields allow.
fn label_prop(description: &'static str) -> Value {
    str_prop(description, MAX_OWNER_BYTES)
}

fn str_prop(description: &'static str, max_len: usize) -> Value {
    json!({
        "type": "string",
        "maxLength": max_len,
        "description": description,
    })
}

fn int_prop(description: &'static str, min: u64, max: u64) -> Value {
    json!({
        "type": "integer",
        "minimum": min,
        "maximum": max,
        "description": description,
    })
}

fn signed_prop(description: &'static str, min: i64, max: i64) -> Value {
    json!({
        "type": "integer",
        "minimum": min,
        "maximum": max,
        "description": description,
    })
}

pub(super) fn req_str<'a>(
    args: &'a Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<&'a str, String> {
    opt_str(args, key, max_len)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("missing or empty string parameter '{key}'"))
}

pub(super) fn opt_str<'a>(
    args: &'a Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            if text.len() > max_len {
                return Err(format!("parameter '{key}' exceeds {max_len} bytes"));
            }
            Ok(Some(text.as_str()))
        }
        Some(_) => Err(format!("parameter '{key}' must be a string")),
    }
}

pub(super) fn req_u64(
    args: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    opt_u64(args, key, min, max)?.ok_or_else(|| format!("missing integer parameter '{key}'"))
}

/// Where the agent says it works (`project`, `worktree`).
pub(super) fn opt_context(args: &Map<String, Value>) -> Result<Option<OwnerContext>, String> {
    let text = |key| {
        opt_str(args, key, MAX_OWNER_BYTES)
            .map(|value| value.map(str::trim).filter(|text| !text.is_empty()))
    };
    let (project, worktree) = (text("project")?, text("worktree")?);
    project
        .map(|project| OwnerContext::new(project, worktree.map(str::to_owned)))
        .transpose()
        .map_err(|error| error.to_string())
}

pub(super) fn opt_u64(
    args: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
) -> Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_u64()
                .ok_or_else(|| format!("parameter '{key}' must be an integer"))?;
            if value < min || value > max {
                return Err(format!("parameter '{key}' must be between {min} and {max}"));
            }
            Ok(Some(value))
        }
        Some(_) => Err(format!("parameter '{key}' must be an integer")),
    }
}

pub(super) fn opt_i64(
    args: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            let value = number
                .as_i64()
                .ok_or_else(|| format!("parameter '{key}' must be an integer"))?;
            if value < min || value > max {
                return Err(format!("parameter '{key}' must be between {min} and {max}"));
            }
            Ok(Some(value))
        }
        Some(_) => Err(format!("parameter '{key}' must be an integer")),
    }
}

pub(super) fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(format!("parameter '{key}' must be a boolean")),
    }
}

pub(super) fn opt_button(args: &Map<String, Value>) -> Result<MachineButton, String> {
    match opt_str(args, "button", 16)? {
        None | Some("left") => Ok(MachineButton::Left),
        Some("right") => Ok(MachineButton::Right),
        Some(other) => Err(format!(
            "invalid button '{other}'; expected 'left' or 'right'"
        )),
    }
}

pub(super) fn req_command(args: &Map<String, Value>) -> Result<Vec<String>, String> {
    let Some(Value::Array(items)) = args.get("command") else {
        return Err("missing array parameter 'command'".into());
    };
    if items.is_empty() || items.len() > MAX_ARGS {
        return Err(format!(
            "parameter 'command' must contain between 1 and {MAX_ARGS} strings"
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(text) = item.as_str() else {
            return Err("every element of 'command' must be a string".into());
        };
        if text.len() > MAX_ARG_LEN {
            return Err(format!("command argument exceeds {MAX_ARG_LEN} bytes"));
        }
        out.push(text.to_owned());
    }
    Ok(out)
}

/// Parses a key combination like `return`, `cmd+q`, or `cmd+shift+4`.
pub(super) fn parse_key_combination(spec: &str) -> Result<(String, Vec<MachineModifier>), String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_KEY_LEN {
        return Err("key must be non-empty and at most 64 bytes".into());
    }
    let parts: Vec<&str> = trimmed.split('+').collect();
    if parts.is_empty() || parts.iter().any(|part| part.trim().is_empty()) {
        return Err(format!("invalid key combination '{spec}'"));
    }
    let Some((key, mods)) = parts.split_last() else {
        return Err(format!("invalid key combination '{spec}'"));
    };
    let mut modifiers = Vec::with_capacity(mods.len());
    for modifier in mods {
        let parsed = match modifier.trim().to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => MachineModifier::Cmd,
            "shift" => MachineModifier::Shift,
            "opt" | "option" | "alt" => MachineModifier::Option,
            "ctrl" | "control" => MachineModifier::Control,
            "fn" | "function" => MachineModifier::Fn,
            other => {
                return Err(format!(
                    "unknown modifier '{other}'; expected cmd, shift, option, control, or fn"
                ));
            }
        };
        if !modifiers.contains(&parsed) {
            modifiers.push(parsed);
        }
    }
    Ok((key.trim().to_owned(), modifiers))
}
