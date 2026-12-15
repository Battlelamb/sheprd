//! `sheprd lock ...`: path-scoped tab file locks and managed agent hooks.
use super::{Args, CliError, unknown, wait_option};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockCommand {
    Claim {
        paths: Vec<PathBuf>,
        all: bool,
        wait: u64,
        reason: Option<String>,
        hook: bool,
    },
    Release {
        paths: Vec<PathBuf>,
        all: bool,
        hook_only: bool,
    },
    List {
        all: bool,
        recent: bool,
    },
    Check {
        paths: Vec<PathBuf>,
    },
    Unlock {
        paths: Vec<PathBuf>,
        force: bool,
    },
    Hook(LockHookCommand),
    Hooks(LockHooksCommand),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockHookCommand {
    PreToolUse { wait: Option<u64> },
    ReleaseTurn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockHooksCommand {
    Install { agent: String },
}

fn take_paths(args: &mut Args) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    while let Some(path) = args.positional() {
        paths.push(PathBuf::from(path));
    }
    paths
}

pub(super) fn command(args: &mut Args) -> Result<LockCommand, CliError> {
    let recent = args.flag("--recent");
    let Some(verb) = args.verb() else {
        return Ok(LockCommand::List {
            all: args.flag("--all"),
            recent,
        });
    };
    if recent && verb != "list" {
        return Err(CliError::InvalidValue("--recent goes with lock list"));
    }
    match verb.to_str() {
        Some("claim") => {
            let all = args.flag("--all");
            let wait = wait_option(args, "--wait")?;
            let reason = args.text_option("--reason")?;
            let hook = args.flag("--hook");
            let paths = take_paths(args);
            if !all && paths.is_empty() {
                return Err(CliError::MissingArgument {
                    command: "lock claim",
                    what: "PATH... or --all",
                });
            }
            Ok(LockCommand::Claim {
                paths,
                all,
                wait,
                reason,
                hook,
            })
        }
        Some("release") => {
            let all = args.flag("--all");
            let hook_only = args.flag("--hook-only");
            let paths = take_paths(args);
            if !all && paths.is_empty() {
                return Err(CliError::MissingArgument {
                    command: "lock release",
                    what: "PATH... or --all",
                });
            }
            Ok(LockCommand::Release {
                paths,
                all,
                hook_only,
            })
        }
        Some("list") => Ok(LockCommand::List {
            all: args.flag("--all"),
            recent: recent || args.flag("--recent"),
        }),
        Some("check") => {
            let paths = take_paths(args);
            if paths.is_empty() {
                return Err(CliError::MissingArgument {
                    command: "lock check",
                    what: "PATH...",
                });
            }
            Ok(LockCommand::Check { paths })
        }
        Some("unlock") => {
            let force = args.flag("--force");
            let paths = take_paths(args);
            if !force {
                return Err(CliError::InvalidValue(
                    "--force is required to break another pane's lock",
                ));
            }
            if paths.is_empty() {
                return Err(CliError::MissingArgument {
                    command: "lock unlock",
                    what: "PATH...",
                });
            }
            Ok(LockCommand::Unlock { paths, force })
        }
        Some("hook") => match args.verb() {
            Some(sub) if sub == "pre-tool-use" => {
                let wait = args.number("--wait", 1..=super::MAX_WAIT)?;
                Ok(LockCommand::Hook(LockHookCommand::PreToolUse { wait }))
            }
            Some(sub) if sub == "release-turn" => {
                Ok(LockCommand::Hook(LockHookCommand::ReleaseTurn))
            }
            Some(sub) => Err(unknown("lock hook", sub)),
            None => Err(CliError::MissingArgument {
                command: "lock hook",
                what: "pre-tool-use|release-turn",
            }),
        },
        Some("hooks") => match args.verb() {
            Some(sub) if sub == "install" => {
                let agent = args.required_text("claude|codex|opencode")?;
                Ok(LockCommand::Hooks(LockHooksCommand::Install { agent }))
            }
            Some(sub) => Err(unknown("lock hooks", sub)),
            None => Err(CliError::MissingArgument {
                command: "lock hooks",
                what: "install AGENT",
            }),
        },
        _ => Err(unknown("lock", verb)),
    }
}
