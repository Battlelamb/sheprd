//! `display`: list, open, close, or capture screenshots from remote host
//! displays and ADB-connected Android devices.

use super::{Context, Output, unexpected};
use crate::{
    cli::control::DisplayCommand,
    control::protocol::{
        Request, Response,
        display::{DisplayOp, Reply},
    },
};
use std::fmt::Write as _;

pub(super) fn display(command: DisplayCommand, context: &Context) -> crate::Result<Output> {
    let op = match command {
        DisplayCommand::Device { target, pane, mode } => DisplayOp::Device { target, pane, mode },
        DisplayCommand::List { host } => DisplayOp::List { host },
        DisplayCommand::Open { target, pane, host } => DisplayOp::Open { target, pane, host },
        DisplayCommand::Close { pane } => DisplayOp::Close { pane },
        DisplayCommand::Screenshot {
            target,
            path,
            host,
            width,
        } => {
            let resolved = std::env::current_dir()
                .map(|dir| dir.join(&path))
                .unwrap_or_else(|_| std::path::PathBuf::from(&path));
            DisplayOp::Screenshot {
                target,
                path: resolved.to_string_lossy().into_owned(),
                host,
                width,
            }
        }
    };
    match context.call(Request::Display, op)? {
        Response::Display {
            reply:
                Reply::Device {
                    id,
                    managed,
                    phone_controlled,
                },
        } => Output::data(
            format!("{id}  managed={managed}  phone_controlled={phone_controlled}"),
            &serde_json::json!({"id":id,"managed":managed,"phone_controlled":phone_controlled}),
        ),
        Response::Display {
            reply: Reply::Displays { host, displays },
        } => {
            let json = serde_json::json!({ "host": host, "displays": displays });
            if displays.is_empty() {
                return Ok(Output::data(format!("No displays found on {host}"), &json)?.nothing());
            }
            let mut text = String::new();
            for item in &displays {
                let _ = writeln!(
                    text,
                    "{}  {}  {}  {}",
                    item.id, item.kind, item.state, item.label
                );
            }
            Output::data(text.trim_end(), &json)
        }
        Response::Display {
            reply: Reply::Opened { pane, target },
        } => Output::data(
            format!("Opened live display {target} in pane {pane}"),
            &serde_json::json!({ "pane": pane, "target": target }),
        ),
        Response::Display {
            reply: Reply::Closed { pane },
        } => Output::data(
            format!("Closed live display in pane {pane}"),
            &serde_json::json!({ "pane": pane }),
        ),
        Response::Display {
            reply:
                Reply::Screenshot {
                    target,
                    path,
                    width,
                    height,
                    bytes,
                },
        } => Output::data(
            format!("Saved {target} screenshot ({width}x{height}, {bytes} bytes) to {path}"),
            &serde_json::json!({
                "target": target,
                "path": path,
                "width": width,
                "height": height,
                "bytes": bytes,
            }),
        ),
        other => Err(unexpected(other)),
    }
}
