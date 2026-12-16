//! CLI parser for native daemon terminal/SSH client subcommands:
//! `a`/`attach`, `ls`, `new`, `capture`, `send`, `wait`, `kill`, `pin`, `ssh`.

use sheprd_daemon::protocol::BootPolicy;

use super::*;
use crate::terminal_ux::{
    CaptureOptions, ClientCommand, KillOptions, NewOptions, NewTarget, PinOptions, SendOptions,
    SshOptions, WaitCondition, WaitOptions,
};

pub(super) fn parse_attach(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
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
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "attach TARGET")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Client(ClientCommand::Attach { target, state_dir }))
}

pub(super) fn parse_ls(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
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
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Client(ClientCommand::Ls { json, state_dir }))
}

pub(super) fn parse_new(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target: Option<NewTarget> = None;
    let mut cwd = None;
    let mut label = None;
    let mut no_attach = false;
    let mut json = false;
    let mut state_dir = None;
    let mut argv = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--cwd") => {
                cwd = Some(args.next().ok_or(Error::MissingValue("--cwd"))?.into());
            }
            Some("--label") => label = Some(utf8(args.next(), "--label")?),
            Some("--no-attach") => no_attach = true,
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some("--") => {
                for item in args.by_ref() {
                    argv.push(utf8(Some(item), "new COMMAND")?);
                }
                if argv.is_empty() {
                    return Err(Error::EmptyCommand);
                }
                break;
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            Some(word) if target.is_none() => {
                target = Some(parse_new_target(word)?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    Ok(Parsed::Client(ClientCommand::New(NewOptions {
        target: target.unwrap_or(NewTarget::Shell),
        cwd,
        label,
        no_attach,
        json,
        state_dir,
        argv,
    })))
}

fn parse_new_target(word: &str) -> Result<NewTarget, Error> {
    if matches!(word, "sh" | "shell") {
        return Ok(NewTarget::Shell);
    }
    let agent: Agent = word
        .parse()
        .map_err(|_| Error::UnknownAgent(word.to_owned()))?;
    Ok(NewTarget::Chat(agent))
}

pub(super) fn parse_capture(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
    let mut lines = None;
    let mut max_bytes = None;
    let mut json = false;
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--lines") => {
                let raw = utf8(args.next(), "--lines")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| Error::MissingValue("--lines"))?;
                lines = Some(parsed);
            }
            Some("--max-bytes") => {
                let raw = utf8(args.next(), "--max-bytes")?;
                let parsed = raw
                    .parse::<usize>()
                    .map_err(|_| Error::MissingValue("--max-bytes"))?;
                max_bytes = Some(parsed);
            }
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "capture ID")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let target = target.ok_or(Error::MissingValue("capture ID"))?;
    Ok(Parsed::Client(ClientCommand::Capture(CaptureOptions {
        target,
        lines,
        max_bytes,
        json,
        state_dir,
    })))
}

pub(super) fn parse_send(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
    let mut parts: Vec<String> = Vec::new();
    let mut no_newline = false;
    let mut json = false;
    let mut state_dir = None;
    let mut literal = false;
    while let Some(arg) = args.next() {
        if !literal {
            match arg.to_str() {
                Some("--no-newline") => {
                    no_newline = true;
                    continue;
                }
                Some("--json") => {
                    json = true;
                    continue;
                }
                Some("--state-dir") => {
                    state_dir = Some(
                        args.next()
                            .ok_or(Error::MissingValue("--state-dir"))?
                            .into(),
                    );
                    continue;
                }
                Some("--") => {
                    literal = true;
                    continue;
                }
                Some(flag) if flag.starts_with('-') && target.is_none() => {
                    return Err(Error::UnknownOption(arg));
                }
                _ => {}
            }
        }
        let text = utf8(Some(arg), "send TEXT")?;
        if target.is_none() {
            target = Some(text);
        } else {
            parts.push(text);
        }
    }
    let target = target.ok_or(Error::MissingValue("send ID"))?;
    if parts.is_empty() {
        return Err(Error::MissingValue("send TEXT"));
    }
    Ok(Parsed::Client(ClientCommand::Send(SendOptions {
        target,
        text: parts.join(" "),
        no_newline,
        json,
        state_dir,
    })))
}

pub(super) fn parse_wait(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
    let mut until: Option<WaitCondition> = None;
    let mut timeout_secs = None;
    let mut json = false;
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--until") => {
                let raw = utf8(args.next(), "--until")?;
                until = Some(match raw.as_str() {
                    "idle" => WaitCondition::Idle,
                    "blocked" => WaitCondition::Blocked,
                    "exit" => WaitCondition::Exit,
                    _ => return Err(Error::UnknownOption(raw.into())),
                });
            }
            Some("--timeout") => {
                let raw = utf8(args.next(), "--timeout")?;
                let parsed = raw
                    .parse::<u64>()
                    .map_err(|_| Error::MissingValue("--timeout"))?;
                timeout_secs = Some(parsed);
            }
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "wait ID")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let target = target.ok_or(Error::MissingValue("wait ID"))?;
    let until = until.ok_or(Error::MissingValue("--until"))?;
    Ok(Parsed::Client(ClientCommand::Wait(WaitOptions {
        target,
        until,
        timeout_secs,
        json,
        state_dir,
    })))
}

pub(super) fn parse_kill(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
    let mut delete = false;
    let mut json = false;
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--delete") => delete = true,
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "kill ID")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let target = target.ok_or(Error::MissingValue("kill ID"))?;
    Ok(Parsed::Client(ClientCommand::Kill(KillOptions {
        target,
        delete,
        json,
        state_dir,
    })))
}

pub(super) fn parse_pin(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut target = None;
    let mut policy: Option<BootPolicy> = None;
    let mut json = false;
    let mut state_dir = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--policy") => {
                let raw = utf8(args.next(), "--policy")?;
                policy = Some(match raw.as_str() {
                    "auto" | "auto_restart" => BootPolicy::AutoRestart,
                    "confirm" => BootPolicy::Confirm,
                    "shell" => BootPolicy::Shell,
                    _ => return Err(Error::UnknownOption(raw.into())),
                });
            }
            Some("--json") => json = true,
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "pin ID")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let target = target.ok_or(Error::MissingValue("pin ID"))?;
    let policy = policy.ok_or(Error::MissingValue("--policy"))?;
    Ok(Parsed::Client(ClientCommand::Pin(PinOptions {
        target,
        policy,
        json,
        state_dir,
    })))
}

pub(super) fn parse_ssh(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let Some(mut args) = unless_help(args) else {
        return Ok(Parsed::Help);
    };
    let mut host = None;
    let mut target = None;
    let mut ssh_args = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--ssh-arg") => {
                ssh_args.push(utf8(args.next(), "--ssh-arg")?);
            }
            Some(flag) if flag.starts_with('-') => return Err(Error::UnknownOption(arg)),
            _ if host.is_none() => {
                host = Some(utf8(Some(arg), "ssh HOST")?);
            }
            _ if target.is_none() => {
                target = Some(utf8(Some(arg), "ssh TARGET")?);
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }
    let host = host.ok_or(Error::MissingValue("ssh HOST"))?;
    Ok(Parsed::Client(ClientCommand::Ssh(SshOptions {
        host,
        target,
        ssh_args,
    })))
}
