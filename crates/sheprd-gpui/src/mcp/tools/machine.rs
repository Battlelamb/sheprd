//! Tools that see and drive a virtual machine (`sheprd machine`), offered
//! only while `[features] mcp_machines` is on too. Input and commands need
//! the client's own reservation (`machine_claim`), which the app checks
//! (`docs/mcp-plan.md`, Machine tools).

use super::{Effect, Spec, integer, none, string};
use crate::cli::control::{
    ControlCommand, ExecCommand, MAX_WAIT, MachineButton, MachineCommand, key_combination,
};
use crate::control::protocol::tabs::MAX_MACHINE_TYPE_CHARS;
use serde_json::json;
use std::path::PathBuf;

/// The longest machine name taken; the app refuses names it cannot keep.
const NAME: usize = 64;
/// The most arguments, and the longest one, a command takes.
const ARGUMENTS: usize = 128;
const ARGUMENT: usize = 4096;
/// The longest key combination, such as `cmd+shift+4`.
const KEY: usize = 64;
/// The largest coordinate: a screen is at most this many pixels across.
const COORDINATE: u64 = 16_384;
/// How long a command may run when the call does not say.
const EXEC_TIMEOUT: u64 = 120;

pub(super) const TOOLS: &[Spec] = &[
    // keep-sorted start
    Spec {
        name: "machine_agent",
        title: "Check a virtual machine's agent",
        description: "Whether Sheprd Agent answers inside a running virtual machine: its screen size and scale, and whether it may see the screen and post input.",
        effect: Effect::Reads,
        properties: || json!({ "name": name_property() }),
        required: &[],
        build: |arguments| {
            Ok(ControlCommand::Machine(MachineCommand::Agent {
                name: name(arguments)?,
            }))
        },
    },
    Spec {
        name: "machine_claim",
        title: "Reserve a virtual machine",
        description: "Reserve a machine for this MCP client, starting nothing. Input and commands need it, so no one else drives it meanwhile. It lasts 15 idle minutes, each use renews it, and it ends when this client disconnects. Waits up to wait_seconds while someone else holds it or no VM slot is free.",
        effect: Effect::Changes,
        properties: || {
            json!({
                "name": name_property(),
                "wait_seconds": integer("How long to wait while busy; 0 only tries.", 0, MAX_WAIT),
            })
        },
        required: &[],
        build: |arguments| {
            Ok(ControlCommand::Machine(MachineCommand::Claim {
                name: name(arguments)?,
                wait: arguments.number("wait_seconds", 0..=MAX_WAIT)?.unwrap_or(0),
            }))
        },
    },
    Spec {
        name: "machine_click",
        title: "Click in a virtual machine",
        description: "Click at x, y in the pixels of this client's last machine_screenshot of the machine (or, before any, of its screen). Needs machine_claim.",
        effect: Effect::Changes,
        properties: || {
            json!({
                "name": name_property(),
                "x": integer("From the left edge.", 0, COORDINATE),
                "y": integer("From the top edge.", 0, COORDINATE),
                "button": { "type": "string", "enum": ["left", "right"], "description": "Which button (default left)." },
                "count": integer("1 for a click, 2 for a double click, 3 for a triple click.", 1, 3),
            })
        },
        required: &["x", "y"],
        build: |arguments| {
            let coordinate = |arguments: &mut super::Arguments, axis| {
                Ok::<_, super::Error>(arguments.required_number(axis, 0..=COORDINATE)? as u32)
            };
            Ok(ControlCommand::Machine(MachineCommand::Click {
                name: name(arguments)?,
                x: coordinate(arguments, "x")?,
                y: coordinate(arguments, "y")?,
                button: arguments
                    .choice("button", "left, right", |text| match text {
                        "left" => Some(MachineButton::Left),
                        "right" => Some(MachineButton::Right),
                        _ => None,
                    })?
                    .unwrap_or(MachineButton::Left),
                count: arguments.number("count", 1..=3)?.unwrap_or(1) as u8,
            }))
        },
    },
    Spec {
        name: "machine_exec",
        title: "Run a command in a virtual machine",
        description: "Run a program as the machine's logged-in user, with no input, and return its exit status and output. Needs machine_claim.",
        effect: Effect::Removes,
        properties: || {
            json!({
                "name": name_property(),
                "command": {
                    "type": "array",
                    "items": { "type": "string", "maxLength": ARGUMENT },
                    "minItems": 1,
                    "maxItems": ARGUMENTS,
                    "description": "The program and its arguments, not run through a shell; use [\"/bin/sh\", \"-c\", \"...\"] for one.",
                },
                "cwd": string("Where it runs; ~/ is the machine's home folder.", ARGUMENT),
                "timeout_seconds": integer("How long it may run before it is stopped (default 120).", 1, MAX_WAIT),
            })
        },
        required: &["command"],
        build: |arguments| {
            Ok(ControlCommand::Machine(MachineCommand::Exec(ExecCommand {
                device: name(arguments)?,
                command: arguments.required_strings("command", ARGUMENTS, ARGUMENT)?,
                cwd: arguments.text("cwd", ARGUMENT)?,
                timeout: arguments
                    .number("timeout_seconds", 1..=MAX_WAIT)?
                    .unwrap_or(EXEC_TIMEOUT),
            })))
        },
    },
    Spec {
        name: "machine_key",
        title: "Press a key in a virtual machine",
        description: "Press one key with modifiers held, spelled like return, escape, tab, cmd+q, or cmd+shift+4 (modifiers: cmd, shift, option, control, fn). Needs machine_claim.",
        effect: Effect::Removes,
        properties: || json!({ "name": name_property(), "key": string("The key and its modifiers.", KEY) }),
        required: &["key"],
        build: |arguments| {
            let name = name(arguments)?;
            let (key, modifiers) = key_combination(&arguments.required_text("key", KEY)?)
                .map_err(|_| super::Error::Type {
                    name: "key",
                    expected: "a key such as return or cmd+q, with modifiers cmd, shift, option, control, or fn",
                })?;
            Ok(ControlCommand::Machine(MachineCommand::Key {
                name,
                key,
                modifiers,
            }))
        },
    },
    Spec {
        name: "machine_list",
        title: "List virtual machines",
        description: "Sheprd's virtual machines with their state, the free and total VM slots, and who has reserved each.",
        effect: Effect::Reads,
        properties: none,
        required: &[],
        build: |_| Ok(ControlCommand::Machine(MachineCommand::List)),
    },
    Spec {
        name: "machine_release",
        title: "Release a virtual machine",
        description: "End this client's reservation of a machine when done with it. The machine keeps running.",
        effect: Effect::Changes,
        properties: || json!({ "name": name_property() }),
        required: &[],
        build: |arguments| {
            Ok(ControlCommand::Machine(MachineCommand::Release {
                name: name(arguments)?,
            }))
        },
    },
    Spec {
        name: "machine_screenshot",
        title: "See a virtual machine's screen",
        description: "A JPEG of a running virtual machine's screen, scaled to fit. Pass coordinates from this picture directly to machine_click (it applies click_scale automatically); the data also gives the picture size, the full screen size, and click_scale. Refused while someone else has reserved the machine.",
        effect: Effect::Reads,
        properties: || json!({ "name": name_property() }),
        required: &[],
        build: |arguments| {
            Ok(ControlCommand::Machine(MachineCommand::Screenshot {
                name: name(arguments)?,
                // `sheprd mcp` gives it a private file of its own to fill.
                path: PathBuf::new(),
            }))
        },
    },
    Spec {
        name: "machine_type",
        title: "Type in a virtual machine",
        description: "Type text as from a keyboard, whatever the machine's layout, into what has focus. Use machine_key for return, tab, and shortcuts. Needs machine_claim.",
        effect: Effect::Removes,
        properties: || {
            json!({
                "name": name_property(),
                "text": { "type": "string", "minLength": 1, "maxLength": MAX_MACHINE_TYPE_CHARS, "description": "What to type, at most 4096 characters." },
            })
        },
        required: &["text"],
        build: |arguments| {
            // Characters, which the app counts, take at most 4 bytes each.
            let text = arguments.required_text("text", MAX_MACHINE_TYPE_CHARS * 4)?;
            if text.chars().count() > MAX_MACHINE_TYPE_CHARS {
                return Err(super::Error::TooLong {
                    name: "text",
                    max: MAX_MACHINE_TYPE_CHARS,
                });
            }
            Ok(ControlCommand::Machine(MachineCommand::Type {
                name: name(arguments)?,
                text,
            }))
        },
    },
    // keep-sorted end
];

fn name_property() -> serde_json::Value {
    string(
        "The machine's name, as machine_list reports it (default: default).",
        NAME,
    )
}

fn name(arguments: &mut super::Arguments) -> Result<String, super::Error> {
    Ok(arguments
        .text("name", NAME)?
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned()))
}
