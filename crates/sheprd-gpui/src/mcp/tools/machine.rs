//! Tools that see and drive a virtual machine (`sheprd machine`), offered
//! only while `[features] mcp_machines` is on too. Input and commands need
//! the client's own reservation (`machine_claim`), which the app checks
//! (`docs/mcp-plan.md`, Machine tools).

use super::{Effect, Spec, integer, signed_integer, string};
use crate::cli::control::{
    ControlCommand, ExecCommand, MAX_WAIT, MachineButton, MachineCommand, key_combination,
};
use crate::control::protocol::tabs::{
    MAX_MACHINE_HOST, MAX_MACHINE_SCROLL_DELTA, MAX_MACHINE_TYPE_CHARS,
};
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
/// How long `machine_wait` waits for the screen to settle when omitted.
const WAIT_TIMEOUT: u64 = 10;

pub(super) const TOOLS: &[Spec] = &[
    // keep-sorted start
    Spec {
        name: "machine_agent",
        title: "Check a virtual machine's agent",
        description: "Whether Sheprd Agent answers inside a running virtual machine: its screen size and scale, and whether it may see the screen and post input.",
        effect: Effect::Reads,
        properties: || json!({ "name": name_property(), "host": host_property() }),
        required: &[],
        build: |arguments| {
            let command = MachineCommand::Agent {
                name: name(arguments)?,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_claim",
        title: "Reserve a virtual machine",
        description: "Reserve a machine for this MCP client, starting nothing. Input and commands need it, so no one else drives it meanwhile. It lasts 15 idle minutes, each use renews it, and it ends when this client disconnects. Waits up to wait_seconds while someone else holds it or no VM slot is free. With host, asks the user before borrowing from that computer.",
        effect: Effect::Changes,
        properties: || {
            json!({
                "name": name_property(),
                "host": host_property(),
                "wait_seconds": integer("How long to wait while busy; 0 only tries.", 0, MAX_WAIT),
            })
        },
        required: &[],
        build: |arguments| {
            let command = MachineCommand::Claim {
                name: name(arguments)?,
                wait: arguments.number("wait_seconds", 0..=MAX_WAIT)?.unwrap_or(0),
            };
            maybe_on(arguments, command)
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
                "host": host_property(),
                "x": integer("From the left edge.", 0, COORDINATE),
                "y": integer("From the top edge.", 0, COORDINATE),
                "button": { "type": "string", "enum": ["left", "right"], "description": "Which button (default left)." },
                "count": integer("1 for a click, 2 for a double click, 3 for a triple click.", 1, 3),
            })
        },
        required: &["x", "y"],
        build: |arguments| {
            let command = MachineCommand::Click {
                name: name(arguments)?,
                x: coordinate(arguments, "x")?,
                y: coordinate(arguments, "y")?,
                button: button(arguments)?,
                count: arguments.number("count", 1..=3)?.unwrap_or(1) as u8,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_drag",
        title: "Drag in a virtual machine",
        description: "Press and drag from (from_x, from_y) to (to_x, to_y) in the pixels of this client's last machine_screenshot of the machine (or, before any, of its screen). Needs machine_claim.",
        effect: Effect::Changes,
        properties: || {
            json!({
                "name": name_property(),
                "host": host_property(),
                "from_x": integer("Start x from the left edge.", 0, COORDINATE),
                "from_y": integer("Start y from the top edge.", 0, COORDINATE),
                "to_x": integer("End x from the left edge.", 0, COORDINATE),
                "to_y": integer("End y from the top edge.", 0, COORDINATE),
                "button": { "type": "string", "enum": ["left", "right"], "description": "Which button to hold (default left)." },
            })
        },
        required: &["from_x", "from_y", "to_x", "to_y"],
        build: |arguments| {
            let command = MachineCommand::Drag {
                name: name(arguments)?,
                from_x: coordinate(arguments, "from_x")?,
                from_y: coordinate(arguments, "from_y")?,
                to_x: coordinate(arguments, "to_x")?,
                to_y: coordinate(arguments, "to_y")?,
                button: button(arguments)?,
            };
            maybe_on(arguments, command)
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
                "host": host_property(),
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
            let command = MachineCommand::Exec(ExecCommand {
                device: name(arguments)?,
                command: arguments.required_strings("command", ARGUMENTS, ARGUMENT)?,
                cwd: arguments.text("cwd", ARGUMENT)?,
                timeout: arguments
                    .number("timeout_seconds", 1..=MAX_WAIT)?
                    .unwrap_or(EXEC_TIMEOUT),
            });
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_key",
        title: "Press a key in a virtual machine",
        description: "Press one key with modifiers held, spelled like return, escape, tab, cmd+q, or cmd+shift+4 (modifiers: cmd, shift, option, control, fn). Needs machine_claim.",
        effect: Effect::Removes,
        properties: || {
            json!({
                "name": name_property(),
                "host": host_property(),
                "key": string("The key and its modifiers.", KEY),
            })
        },
        required: &["key"],
        build: |arguments| {
            let name = name(arguments)?;
            let (key, modifiers) = key_combination(&arguments.required_text("key", KEY)?)
                .map_err(|_| super::Error::Type {
                    name: "key",
                    expected: "a key such as return or cmd+q, with modifiers cmd, shift, option, control, or fn",
                })?;
            let command = MachineCommand::Key {
                name,
                key,
                modifiers,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_list",
        title: "List virtual machines",
        description: "Sheprd's virtual machines with their state, the free and total VM slots, and who has reserved each.",
        effect: Effect::Reads,
        properties: || json!({ "host": host_property() }),
        required: &[],
        build: |arguments| maybe_on(arguments, MachineCommand::List),
    },
    Spec {
        name: "machine_move",
        title: "Move pointer in a virtual machine",
        description: "Move the pointer to x, y in the pixels of this client's last machine_screenshot of the machine (or, before any, of its screen) without clicking. Needs machine_claim.",
        effect: Effect::Changes,
        properties: || {
            json!({
                "name": name_property(),
                "host": host_property(),
                "x": integer("From the left edge.", 0, COORDINATE),
                "y": integer("From the top edge.", 0, COORDINATE),
            })
        },
        required: &["x", "y"],
        build: |arguments| {
            let command = MachineCommand::Move {
                name: name(arguments)?,
                x: coordinate(arguments, "x")?,
                y: coordinate(arguments, "y")?,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_release",
        title: "Release a virtual machine",
        description: "End this client's reservation of a machine when done with it. The machine keeps running.",
        effect: Effect::Changes,
        properties: || json!({ "name": name_property(), "host": host_property() }),
        required: &[],
        build: |arguments| {
            let command = MachineCommand::Release {
                name: name(arguments)?,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_screenshot",
        title: "See a virtual machine's screen",
        description: "A JPEG of a running virtual machine's screen, scaled to fit. Pass coordinates from this picture directly to machine_click, machine_scroll, machine_drag, or machine_move (they apply click_scale automatically); the data also gives the picture size, the full screen size, and click_scale. Refused while someone else has reserved the machine.",
        effect: Effect::Reads,
        properties: || json!({ "name": name_property(), "host": host_property() }),
        required: &[],
        build: |arguments| {
            let command = MachineCommand::Screenshot {
                name: name(arguments)?,
                // `sheprd mcp` gives it a private file of its own to fill.
                path: PathBuf::new(),
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_scroll",
        title: "Scroll in a virtual machine",
        description: "Scroll the wheel at x, y in the pixels of this client's last machine_screenshot of the machine (or, before any, of its screen). Positive delta_y scrolls down; negative scrolls up; positive delta_x scrolls right. Needs machine_claim.",
        effect: Effect::Changes,
        properties: || {
            let max = i64::from(MAX_MACHINE_SCROLL_DELTA);
            json!({
                "name": name_property(),
                "host": host_property(),
                "x": integer("From the left edge.", 0, COORDINATE),
                "y": integer("From the top edge.", 0, COORDINATE),
                "delta_x": signed_integer("Horizontal wheel notches (positive right, negative left; default 0).", -max, max),
                "delta_y": signed_integer("Vertical wheel notches (positive down, negative up).", -max, max),
            })
        },
        required: &["x", "y", "delta_y"],
        build: |arguments| {
            let max = i64::from(MAX_MACHINE_SCROLL_DELTA);
            let delta_x = arguments.signed_number("delta_x", -max..=max)?.unwrap_or(0) as i32;
            let delta_y = arguments.required_signed_number("delta_y", -max..=max)? as i32;
            if delta_x == 0 && delta_y == 0 {
                return Err(super::Error::Type {
                    name: "delta_y",
                    expected: "a non-zero delta_x or delta_y",
                });
            }
            let command = MachineCommand::Scroll {
                name: name(arguments)?,
                x: coordinate(arguments, "x")?,
                y: coordinate(arguments, "y")?,
                delta_x,
                delta_y,
            };
            maybe_on(arguments, command)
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
                "host": host_property(),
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
            let command = MachineCommand::Type {
                name: name(arguments)?,
                text,
            };
            maybe_on(arguments, command)
        },
    },
    Spec {
        name: "machine_wait",
        title: "Wait for a virtual machine's screen to settle",
        description: "Wait until two consecutive screen frames of the virtual machine have the same hash, or until timeout_seconds elapses. Refused while someone else has reserved the machine.",
        effect: Effect::Reads,
        properties: || {
            json!({
                "name": name_property(),
                "host": host_property(),
                "timeout_seconds": integer("How long to wait for the screen to settle (default 10).", 1, MAX_WAIT),
            })
        },
        required: &[],
        build: |arguments| {
            let command = MachineCommand::Wait {
                name: name(arguments)?,
                timeout: arguments
                    .number("timeout_seconds", 1..=MAX_WAIT)?
                    .unwrap_or(WAIT_TIMEOUT),
            };
            maybe_on(arguments, command)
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

fn host_property() -> serde_json::Value {
    string(
        "Another connected host's ID or label to borrow the virtual machine from (omit for this computer).",
        MAX_MACHINE_HOST,
    )
}

fn name(arguments: &mut super::Arguments) -> Result<String, super::Error> {
    Ok(arguments
        .text("name", NAME)?
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "default".to_owned()))
}

fn coordinate(arguments: &mut super::Arguments, axis: &'static str) -> Result<u32, super::Error> {
    Ok(arguments.required_number(axis, 0..=COORDINATE)? as u32)
}

fn button(arguments: &mut super::Arguments) -> Result<MachineButton, super::Error> {
    Ok(arguments
        .choice("button", "left, right", |text| match text {
            "left" => Some(MachineButton::Left),
            "right" => Some(MachineButton::Right),
            _ => None,
        })?
        .unwrap_or(MachineButton::Left))
}

fn maybe_on(
    arguments: &mut super::Arguments,
    command: MachineCommand,
) -> Result<ControlCommand, super::Error> {
    let host = arguments
        .text("host", MAX_MACHINE_HOST)?
        .filter(|host| !host.trim().is_empty());
    let command = match host {
        Some(host) => MachineCommand::On {
            host,
            command: Box::new(command),
        },
        None => command,
    };
    Ok(ControlCommand::Machine(command))
}
