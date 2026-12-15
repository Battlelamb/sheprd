//! `sheprd traces ...`: local agent session traces and worktree file-edit attribution.
use super::{Args, CliError, unknown};
use std::path::PathBuf;

/// Default lookback window in hours for `sheprd traces files`.
pub const DEFAULT_HOURS: u64 = 6;
/// Default session limit for `sheprd traces files` and `sheprd traces list`.
pub const DEFAULT_LIMIT: usize = 20;
/// Default day window for `sheprd traces overlap`.
pub const DEFAULT_DAYS: u32 = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TracesCommand {
    /// Which recent sessions in this checkout/worktree edited files (or `paths`).
    Files {
        paths: Vec<String>,
        cwd: Option<PathBuf>,
        hours: u64,
        limit: usize,
    },
    /// Recent indexed sessions in this checkout (or everywhere with `--all`).
    List {
        cwd: Option<PathBuf>,
        all: bool,
        agent: Option<String>,
        limit: usize,
    },
    /// Concurrent active sessions over recent days, or participants at `--at`.
    Overlap {
        days: u32,
        agent: Option<String>,
        host: Option<String>,
        at: Option<i64>,
    },
}

fn take_paths(args: &mut Args) -> Result<Vec<String>, CliError> {
    let mut paths = Vec::new();
    while let Some(path) = args.optional_text()? {
        paths.push(path);
    }
    Ok(paths)
}

pub(super) fn command(args: &mut Args) -> Result<TracesCommand, CliError> {
    // Parse flags that may appear without an explicit `files` subcommand.
    let cwd = args.text_option("--cwd")?.map(PathBuf::from);
    let hours = args.number("--hours", 1..=720)?;
    let limit = args.number("--limit", 1..=200)?;

    let Some(verb) = args.verb() else {
        return Ok(TracesCommand::Files {
            paths: Vec::new(),
            cwd,
            hours: hours.unwrap_or(DEFAULT_HOURS),
            limit: limit.unwrap_or(DEFAULT_LIMIT).min(64),
        });
    };
    match verb.to_str() {
        Some("files") => {
            let paths = take_paths(args)?;
            Ok(TracesCommand::Files {
                paths,
                cwd,
                hours: hours.unwrap_or(DEFAULT_HOURS),
                limit: limit.unwrap_or(DEFAULT_LIMIT).min(64),
            })
        }
        Some("list") => {
            if hours.is_some() {
                return Err(CliError::InvalidValue("--hours goes with traces files"));
            }
            let all = args.flag("--all");
            let agent = args.text_option("--agent")?;
            Ok(TracesCommand::List {
                cwd,
                all,
                agent,
                limit: limit.unwrap_or(DEFAULT_LIMIT),
            })
        }
        Some("overlap") => {
            if cwd.is_some() || hours.is_some() || limit.is_some() {
                return Err(CliError::InvalidValue(
                    "--cwd, --hours, and --limit do not apply to traces overlap",
                ));
            }
            let days = args
                .number("--days", 1..=365)?
                .map(|n| n as u32)
                .unwrap_or(DEFAULT_DAYS);
            let agent = args.text_option("--agent")?;
            let host = args.text_option("--host")?;
            let at = args
                .text_option("--at")?
                .map(|raw| {
                    raw.parse::<i64>()
                        .map_err(|_| CliError::InvalidValue("UNIX_MILLISECONDS"))
                })
                .transpose()?;
            Ok(TracesCommand::Overlap {
                days,
                agent,
                host,
                at,
            })
        }
        _ => {
            // Treat any non-flag positional token as the first path filter for
            // the default `files` subcommand (`sheprd traces src/a.rs`), while
            // rejecting unknown flags such as `--unknown`.
            let Some(first) = verb.to_str().filter(|raw| !raw.starts_with('-')) else {
                return Err(unknown("traces", verb));
            };
            let mut paths = vec![first.to_owned()];
            paths.extend(take_paths(args)?);
            Ok(TracesCommand::Files {
                paths,
                cwd,
                hours: hours.unwrap_or(DEFAULT_HOURS),
                limit: limit.unwrap_or(DEFAULT_LIMIT).min(64),
            })
        }
    }
}
