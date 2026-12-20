//! `machine agent|exec|screenshot|click|scroll|drag|move|wait|type|key`:
//! work inside a virtual machine through Sheprd Agent there.
use super::{Args, CliError, MAX_WAIT, MachineButton, MachineCommand, MachineModifier, exec};
use crate::control::protocol::tabs::MAX_MACHINE_SCROLL_DELTA;

/// Default timeout for `machine wait` when `--timeout` is omitted.
const DEFAULT_WAIT_TIMEOUT: u64 = 10;

pub(super) fn parse(verb: &str, args: &mut Args) -> Result<MachineCommand, CliError> {
    Ok(match verb {
        "agent" => MachineCommand::Agent {
            name: args.required_text("NAME")?,
        },
        "exec" => MachineCommand::Exec(exec::parse_for(args, "machine exec", "NAME")?),
        "screenshot" => MachineCommand::Screenshot {
            name: args.required_text("NAME")?,
            path: args.required("PATH")?.into(),
        },
        "click" => {
            let button = if args.flag("--right") {
                MachineButton::Right
            } else {
                MachineButton::Left
            };
            let count = if args.flag("--double") { 2 } else { 1 };
            MachineCommand::Click {
                name: args.required_text("NAME")?,
                x: coordinate(args, "X")?,
                y: coordinate(args, "Y")?,
                button,
                count,
            }
        }
        "scroll" => {
            let name = args.required_text("NAME")?;
            let x = coordinate(args, "X")?;
            let y = coordinate(args, "Y")?;
            let range = -MAX_MACHINE_SCROLL_DELTA..=MAX_MACHINE_SCROLL_DELTA;
            let delta_x = args.required_signed("DX", range.clone())?;
            let delta_y = args.required_signed("DY", range)?;
            if delta_x == 0 && delta_y == 0 {
                return Err(CliError::InvalidValue("DY"));
            }
            MachineCommand::Scroll {
                name,
                x,
                y,
                delta_x,
                delta_y,
            }
        }
        "drag" => {
            let button = if args.flag("--right") {
                MachineButton::Right
            } else {
                MachineButton::Left
            };
            MachineCommand::Drag {
                name: args.required_text("NAME")?,
                from_x: coordinate(args, "FROM_X")?,
                from_y: coordinate(args, "FROM_Y")?,
                to_x: coordinate(args, "TO_X")?,
                to_y: coordinate(args, "TO_Y")?,
                button,
            }
        }
        "move" => MachineCommand::Move {
            name: args.required_text("NAME")?,
            x: coordinate(args, "X")?,
            y: coordinate(args, "Y")?,
        },
        "wait" => {
            let timeout = args
                .number("--timeout", 1..=MAX_WAIT)?
                .unwrap_or(DEFAULT_WAIT_TIMEOUT);
            MachineCommand::Wait {
                name: args.required_text("NAME")?,
                timeout,
            }
        }
        "type" => MachineCommand::Type {
            name: args.required_text("NAME")?,
            text: args.required_text("TEXT")?,
        },
        _ => {
            let name = args.required_text("NAME")?;
            let (key, modifiers) = combination(&args.required_text("KEY")?)?;
            MachineCommand::Key {
                name,
                key,
                modifiers,
            }
        }
    })
}

fn coordinate(args: &mut Args, what: &'static str) -> Result<u32, CliError> {
    args.required_text(what)?
        .parse()
        .map_err(|_| CliError::InvalidValue(what))
}

/// A key and the modifiers held with it, as `cmd+shift+4` spells them.
pub(crate) fn combination(text: &str) -> Result<(String, Vec<MachineModifier>), CliError> {
    let text = text.to_lowercase();
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = parts.pop().filter(|key| !key.is_empty());
    let Some(key) = key else {
        return Err(CliError::InvalidValue("KEY"));
    };
    let modifiers = parts
        .into_iter()
        .map(|part| MachineModifier::parse(part).ok_or(CliError::InvalidValue("KEY")))
        .collect::<Result<_, _>>()?;
    Ok((key.to_owned(), modifiers))
}
