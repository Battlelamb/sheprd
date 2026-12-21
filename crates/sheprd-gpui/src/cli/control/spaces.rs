//! `space create`, `space list`, `space close`, and `space closed [list|forget]`.
use super::{Args, CliError, unknown};
use crate::{
    cli::args::utf8,
    control::protocol::work::{ClosedFilter, ClosedForget, MAX_CLOSE_SPACES},
};
use sheprd_backend::TerminalBackend;

/// The most IDs one `forget` names: as many closed spaces as the app keeps.
const MAX_IDS: usize = 128;
const MAX_LABEL: usize = 256;
const MAX_PATH: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpaceCommand {
    /// Create a new space (workspace), picking the last- or most-used backend
    /// when none is named.
    Create {
        cwd: Option<String>,
        label: Option<String>,
        backend: Option<TerminalBackend>,
        focus: bool,
        /// The host to create it on, by ID or label; absent, the caller's.
        host: Option<String>,
    },
    /// Every space the app keeps on the caller's host, Git or not.
    List,
    /// Close spaces the app keeps on the caller's host, ending their
    /// terminals; never the caller's own, and a busy one only with `force`.
    Close {
        ids: Vec<String>,
        force: bool,
        dry_run: bool,
    },
    /// The closed spaces the window's hosts keep.
    ClosedList(ClosedFilter),
    /// Forget closed spaces' reopen entries; never a folder.
    ClosedForget(ClosedForget),
}

pub(super) fn space(args: &mut Args) -> Result<SpaceCommand, CliError> {
    match args.verb() {
        Some(verb) if verb == "create" => create(args),
        Some(verb) if verb == "list" => Ok(SpaceCommand::List),
        Some(verb) if verb == "close" => close(args),
        Some(verb) if verb == "closed" => closed(args),
        Some(verb) => Err(unknown("space", verb)),
        None => Err(CliError::MissingArgument {
            command: "space",
            what: "create|list|close|closed",
        }),
    }
}

fn close(args: &mut Args) -> Result<SpaceCommand, CliError> {
    // Flags first, so they are never taken for an ID.
    let force = args.flag("--force");
    let dry_run = args.flag("--dry-run");
    let mut ids = Vec::new();
    while let Some(id) = args.positional() {
        if ids.len() == MAX_CLOSE_SPACES {
            return Err(CliError::InvalidValue("ID: at most 128"));
        }
        let id = utf8(id)?;
        if id.is_empty() || id.chars().any(char::is_control) {
            return Err(CliError::InvalidValue("ID"));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(CliError::MissingArgument {
            command: "space close",
            what: "ID...",
        });
    }
    Ok(SpaceCommand::Close {
        ids,
        force,
        dry_run,
    })
}

fn create(args: &mut Args) -> Result<SpaceCommand, CliError> {
    let backend = args
        .text_option("--backend")?
        .map(|name| {
            TerminalBackend::parse(&name).ok_or(CliError::InvalidValue(
                "--backend (herdr, herdr-core, tmux, sheprd)",
            ))
        })
        .transpose()?;
    let label = args.text_option("--label")?.map(valid_label).transpose()?;
    let host = args
        .text_option("--host")?
        .map(|host| {
            let host = host.trim();
            (!host.is_empty() && host.len() <= MAX_LABEL && !host.chars().any(char::is_control))
                .then(|| host.to_owned())
                .ok_or(CliError::InvalidValue("--host"))
        })
        .transpose()?;
    let focus = args.flag("--focus");
    let no_focus = args.flag("--no-focus");
    if focus && no_focus {
        return Err(CliError::Conflicting("--focus", "--no-focus"));
    }
    let cwd = args
        .positional()
        .map(|dir| absolute(dir, "DIR"))
        .transpose()?;
    Ok(SpaceCommand::Create {
        cwd,
        label,
        backend,
        focus,
        host,
    })
}

fn closed(args: &mut Args) -> Result<SpaceCommand, CliError> {
    // Options first, so their values are never taken for the verb or an ID.
    let filter = ClosedFilter {
        repo: args
            .option("--repo")?
            .map(|path| absolute(path, "--repo"))
            .transpose()?,
        gone: args.flag("--gone"),
        merged: args.flag("--merged"),
    };
    let all = args.flag("--all");
    let dry_run = args.flag("--dry-run");
    let forget = match args.positional() {
        None => false,
        Some(verb) if verb == "list" => false,
        Some(verb) if verb == "forget" => true,
        Some(verb) => return Err(unknown("space closed", verb)),
    };
    if !forget {
        if all {
            return Err(CliError::Conflicting("--all", "list"));
        }
        if dry_run {
            return Err(CliError::Conflicting("--dry-run", "list"));
        }
        return Ok(SpaceCommand::ClosedList(filter));
    }
    let mut ids = Vec::new();
    while let Some(id) = args.positional() {
        if ids.len() == MAX_IDS {
            return Err(CliError::InvalidValue("ID: at most 128"));
        }
        ids.push(utf8(id)?);
    }
    if !ids.is_empty() && (all || !filter.is_empty()) {
        return Err(CliError::Conflicting(
            "ID",
            "--gone, --merged, --repo, or --all",
        ));
    }
    if all && !filter.is_empty() {
        return Err(CliError::Conflicting(
            "--all",
            "--gone, --merged, or --repo",
        ));
    }
    if ids.is_empty() && filter.is_empty() && !all {
        return Err(CliError::MissingArgument {
            command: "space closed forget",
            what: "ID..., --gone, --merged, --repo PATH, or --all",
        });
    }
    Ok(SpaceCommand::ClosedForget(ClosedForget {
        ids,
        filter,
        all,
        dry_run,
    }))
}

fn valid_label(label: String) -> Result<String, CliError> {
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_LABEL || trimmed.chars().any(char::is_control) {
        return Err(CliError::InvalidValue(
            "--label (1-256 characters, no control characters)",
        ));
    }
    Ok(trimmed.to_owned())
}

/// A path made absolute against the current directory, for `flag`: `DIR`,
/// `--repo`, or `--cwd`.
pub(super) fn absolute(path: std::ffi::OsString, flag: &'static str) -> Result<String, CliError> {
    let (missing, bad) = match flag {
        "DIR" => (
            "DIR: no such path",
            "DIR: path over 4096 bytes or contains control characters",
        ),
        "--cwd" => (
            "--cwd: no such path",
            "--cwd: path over 4096 bytes or contains control characters",
        ),
        _ => (
            "--repo: no such path",
            "--repo: path over 4096 bytes or contains control characters",
        ),
    };
    let path = std::path::absolute(&path).map_err(|_| CliError::InvalidValue(missing))?;
    let text = utf8(path.into_os_string())?;
    if text.len() > MAX_PATH || text.chars().any(char::is_control) {
        return Err(CliError::InvalidValue(bad));
    }
    Ok(text)
}
