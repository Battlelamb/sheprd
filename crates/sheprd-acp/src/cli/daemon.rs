//! CLI parser for `sheprd-acp daemon ...`.

use super::*;
use crate::daemon::Command;

pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let Some(first) = args.next() else {
        return Ok(Parsed::Daemon(Command::Serve {
            state_dir: None,
            auto_continue_on_reboot: true,
        }));
    };
    match first.to_str() {
        Some("serve") => parse_serve(args),
        Some("status") => parse_status(args),
        Some("stop") => parse_stop(args),
        Some("install-service") => parse_no_args(args, Command::InstallService),
        Some("uninstall-service") => parse_no_args(args, Command::UninstallService),
        Some("shell-init") => parse_shell_init(args),
        Some(flag) if flag.starts_with('-') => parse_serve(std::iter::once(first).chain(args)),
        _ => Err(Error::UnknownOption(first)),
    }
}

fn parse_serve(mut args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut state_dir = None;
    let mut auto_continue_on_reboot = true;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some("--no-auto-continue") => auto_continue_on_reboot = false,
            Some("-h" | "--help") => return Ok(Parsed::Help),
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Daemon(Command::Serve {
        state_dir,
        auto_continue_on_reboot,
    }))
}

fn parse_status(mut args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut json = false;
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some("-h" | "--help") => return Ok(Parsed::Help),
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Daemon(Command::Status { json, state_dir }))
}

fn parse_stop(mut args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some("-h" | "--help") => return Ok(Parsed::Help),
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Daemon(Command::Stop { state_dir }))
}

fn parse_no_args(
    mut args: impl Iterator<Item = OsString>,
    command: Command,
) -> Result<Parsed, Error> {
    match args.next() {
        None => Ok(Parsed::Daemon(command)),
        Some(arg) if matches!(arg.to_str(), Some("-h" | "--help")) => Ok(Parsed::Help),
        Some(extra) => Err(Error::UnknownOption(extra)),
    }
}

fn parse_shell_init(mut args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let shell_arg = args.next().ok_or(Error::MissingValue(
        crate::daemon::shell_init::ShellKind::NAMES,
    ))?;
    if matches!(shell_arg.to_str(), Some("-h" | "--help")) {
        return Ok(Parsed::Help);
    }
    let shell_name = shell_arg
        .to_str()
        .ok_or_else(|| Error::UnknownOption(shell_arg.clone()))?;
    let shell = crate::daemon::shell_init::ShellKind::parse(shell_name)
        .ok_or(Error::UnknownOption(shell_arg))?;
    if let Some(extra) = args.next() {
        if matches!(extra.to_str(), Some("-h" | "--help")) {
            return Ok(Parsed::Help);
        }
        return Err(Error::UnknownOption(extra));
    }
    Ok(Parsed::Daemon(Command::ShellInit(shell)))
}
