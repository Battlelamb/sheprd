use super::*;
use crate::pty::{
    HolderOptions,
    host::{DEFAULT_COLS, DEFAULT_ROWS},
};
use sheprd_daemon::{boot::BootId, paths::validate_path_id, protocol::TerminalId};

pub(super) fn parse_holder(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut args = args.into_iter();
    let mut terminal_id: Option<TerminalId> = None;
    let mut state_dir: Option<PathBuf> = None;
    let mut socket_path: Option<PathBuf> = None;
    let mut scrollback_dir: Option<PathBuf> = None;
    let mut restore_banner: Option<String> = None;
    let mut boot_id: Option<BootId> = None;
    let mut cwd: Option<PathBuf> = None;
    let mut cols = DEFAULT_COLS;
    let mut rows = DEFAULT_ROWS;
    let mut announce_ready = false;
    let mut detach = true;
    let mut env = Vec::new();
    let mut argv = Vec::new();

    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => return Ok(Parsed::Help),
            Some("--id") => {
                let raw = utf8(args.next(), "--id")?;
                validate_path_id(&raw).map_err(|_| Error::InvalidTerminal)?;
                let id = TerminalId::new(raw).map_err(|_| Error::InvalidTerminal)?;
                terminal_id = Some(id);
            }
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--state-dir"))?
                        .into(),
                );
            }
            Some("--socket") => {
                socket_path = Some(args.next().ok_or(Error::MissingValue("--socket"))?.into());
            }
            Some("--scrollback" | "--scrollback-dir") => {
                scrollback_dir = Some(
                    args.next()
                        .ok_or(Error::MissingValue("--scrollback-dir"))?
                        .into(),
                );
            }
            Some("--restore-banner") => {
                restore_banner = Some(utf8(args.next(), "--restore-banner")?);
            }
            Some("--boot-id") => {
                let raw = utf8(args.next(), "--boot-id")?;
                let parsed = BootId::new(raw).map_err(|_| Error::MissingValue("--boot-id"))?;
                boot_id = Some(parsed);
            }
            Some("--cwd") => {
                cwd = Some(args.next().ok_or(Error::MissingValue("--cwd"))?.into());
            }
            Some("--cols") => {
                cols = utf8(args.next(), "--cols")?
                    .parse::<u16>()
                    .map_err(|_| Error::MissingValue("--cols"))?;
            }
            Some("--rows") => {
                rows = utf8(args.next(), "--rows")?
                    .parse::<u16>()
                    .map_err(|_| Error::MissingValue("--rows"))?;
            }
            Some("--env") => {
                let raw = utf8(args.next(), "--env")?;
                let Some((key, value)) = raw.split_once('=') else {
                    return Err(Error::MissingValue("--env"));
                };
                if key.is_empty() {
                    return Err(Error::MissingValue("--env"));
                }
                env.push((key.to_owned(), value.to_owned()));
            }
            Some("--announce-ready") => announce_ready = true,
            Some("--no-detach") => detach = false,
            Some("--") => {
                for item in args.by_ref() {
                    argv.push(utf8(Some(item), "pty-holder COMMAND")?);
                }
                break;
            }
            _ => return Err(Error::UnknownOption(arg)),
        }
    }

    let terminal_id = terminal_id.ok_or(Error::MissingValue("--id"))?;
    Ok(Parsed::PtyHolder(HolderOptions {
        announce_ready,
        argv,
        boot_id,
        cols,
        cwd,
        detach,
        env,
        restore_banner,
        rows,
        scrollback_dir,
        socket_path,
        state_dir,
        terminal_id,
    }))
}

pub(super) fn parse_exec(args: impl Iterator<Item = OsString>) -> Result<Parsed, Error> {
    let mut args = args.into_iter().peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        return Ok(Parsed::Help);
    }
    if args.peek().is_some_and(|arg| arg == "--") {
        args.next();
    }
    let program = args.next().ok_or(Error::EmptyCommand)?;
    Ok(Parsed::PtyExec {
        program,
        args: args.collect(),
    })
}
