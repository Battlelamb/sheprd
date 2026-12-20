//! Local, headless vault commands. Only exec opens the environment file.

use super::{Error, Ledger, audit, env_file, remove};
use crate::{
    app::enroll::default_state_dir,
    control::vault::Target,
    server::{Invocation, ParseError},
};
use secrecy::ExposeSecret as _;
use serde::Serialize;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{self, ExitCode},
};

#[derive(Debug, Eq, PartialEq)]
pub struct Command {
    state_dir: Option<PathBuf>,
    action: Action,
}

#[derive(Debug, Eq, PartialEq)]
enum Action {
    Exec {
        program: OsString,
        args: Vec<OsString>,
    },
    List {
        json: bool,
    },
    Log {
        json: bool,
        from: Option<String>,
        since: Option<u64>,
    },
}

pub(crate) fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Invocation, ParseError> {
    let invalid = || ParseError::Value { option: "secret" };
    let verb = args.next().ok_or_else(invalid)?;
    if verb == "--help" || verb == "-h" {
        return Ok(Invocation::Help);
    }
    let mut state_dir = None;
    let mut json = false;
    let mut from = None;
    let mut since = None;
    while let Some(option) = args.next() {
        match option.to_str() {
            Some("-h" | "--help") => return Ok(Invocation::Help),
            Some("--state-dir") => {
                state_dir = Some(
                    args.next()
                        .ok_or(ParseError::Missing("--state-dir"))?
                        .into(),
                );
            }
            Some("--json") if verb != "exec" => json = true,
            Some("--from") if verb == "log" => {
                from = Some(
                    args.next()
                        .ok_or(ParseError::Missing("--from"))?
                        .into_string()
                        .map_err(|_| invalid())?,
                );
            }
            Some("--since") if verb == "log" => {
                since = Some(
                    args.next()
                        .ok_or(ParseError::Missing("--since"))?
                        .to_str()
                        .and_then(|s| s.parse().ok())
                        .ok_or(ParseError::Value { option: "--since" })?,
                );
            }
            Some("--") if verb == "exec" => {
                let program = args.next().ok_or(ParseError::Missing("COMMAND"))?;
                return Ok(Invocation::Secret(Command {
                    state_dir,
                    action: Action::Exec {
                        program,
                        args: args.collect(),
                    },
                }));
            }
            _ => return Err(invalid()),
        }
    }
    let action = match verb.to_str() {
        Some("list") => Action::List { json },
        Some("log") => Action::Log { json, from, since },
        _ => return Err(invalid()),
    };
    Ok(Invocation::Secret(Command { state_dir, action }))
}

impl Command {
    pub fn run(self) -> ExitCode {
        match self.run_with(io::stdout().lock()) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("secret: {error}");
                ExitCode::FAILURE
            }
        }
    }

    fn run_with(self, out: impl Write) -> Result<ExitCode, Error> {
        let dir = self
            .state_dir
            .or_else(default_state_dir)
            .map(|dir| dir.join("vault"));
        let directory = || dir.as_deref().ok_or(Error::NoStateDir);
        match self.action {
            Action::List { json } => {
                let ledger = Ledger::load(directory()?)?;
                let rows: Vec<_> = ledger
                    .entries()
                    .iter()
                    .map(|entry| Held {
                        name: &entry.name,
                        target: remove::target(entry),
                        dest: &entry.dest,
                        device: &entry.device.0,
                        time: entry.written,
                        generation: entry.generation,
                    })
                    .collect();
                print_rows(out, json, &rows, |row| {
                    format!(
                        "{}  {}  {}  {}  from {}  generation {}",
                        row.time,
                        row.name.escape_debug(),
                        place(&row.target),
                        row.dest.escape_debug(),
                        row.device.escape_debug(),
                        row.generation
                    )
                })
            }
            Action::Log { json, from, since } => {
                let rows = audit::read(directory()?, from.as_deref(), since)?;
                print_rows(out, json, &rows, |row| {
                    let request = row
                        .request
                        .as_deref()
                        .map(|id| format!("  request {}", id.escape_debug()))
                        .unwrap_or_default();
                    format!(
                        "{}  {}  {}  {}  {}  from {}{}  {}",
                        row.time,
                        row.action.escape_debug(),
                        row.name.escape_debug(),
                        place(&row.target),
                        row.dest.escape_debug(),
                        row.device.escape_debug(),
                        request,
                        row.result.escape_debug()
                    )
                })
            }
            Action::Exec { program, args } => {
                let mut child = child(dir.as_deref(), &program, &args);
                #[cfg(unix)]
                {
                    use std::os::unix::process::CommandExt as _;
                    return Err(Error::Exec(child.exec()));
                }
                #[cfg(not(unix))]
                {
                    let status = child.status().map_err(Error::Exec)?;
                    return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
                }
            }
        }
        .map_err(Error::Output)
    }
}

fn child(dir: Option<&Path>, program: &OsStr, args: &[OsString]) -> process::Command {
    let mut child = sheprd_client::new_command(program);
    child.args(args);
    if let Some(dir) = dir
        && let Ok(entries) = env_file::read(dir)
    {
        for (key, value) in entries {
            // Respect a caller explicitly clearing a variable with KEY=.
            if !std::env::var_os(&key).is_some_and(|v| v.is_empty()) {
                child.env(key, value.expose_secret());
            }
        }
    }
    child
}

#[derive(Serialize)]
struct Held<'a> {
    name: &'a str,
    target: Target,
    dest: &'a str,
    device: &'a str,
    time: u64,
    generation: u64,
}

fn place(target: &Target) -> String {
    match target {
        Target::Computer => "computer".into(),
        Target::Workspace { workspace } => format!("workspace {}", workspace.escape_debug()),
    }
}

fn print_rows<T: Serialize>(
    mut out: impl Write,
    json: bool,
    rows: &[T],
    line: impl Fn(&T) -> String,
) -> io::Result<ExitCode> {
    if json {
        serde_json::to_writer(&mut out, rows)?;
        writeln!(out)?;
    } else {
        for row in rows {
            writeln!(out, "{}", line(row))?;
        }
    }
    Ok(if rows.is_empty() {
        ExitCode::from(4)
    } else {
        ExitCode::SUCCESS
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{control::DeviceId, vault::ledger::Entry};
    use serde_json::Value;

    fn command(state: &Path, args: &[&str]) -> Command {
        let args = ["sheprd-remote-control", "secret", args[0], "--state-dir"]
            .into_iter()
            .map(OsString::from)
            .chain([state.as_os_str().to_owned()])
            .chain(args[1..].iter().map(OsString::from));
        let Invocation::Secret(command) = crate::server::parse(args).unwrap() else {
            panic!("not a secret invocation")
        };
        assert_eq!(command.state_dir.as_deref(), Some(state));
        command
    }

    #[test]
    fn list_and_log_print_metadata_only_and_signal_no_matches() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("vault");
        let read = |args: &[&str], expected| {
            let mut bytes = Vec::new();
            let cmd = command(state.path(), args);
            assert_eq!(cmd.run_with(&mut bytes).unwrap(), expected);
            let text = String::from_utf8(bytes).unwrap();
            assert!(!text.contains("private-value"));
            text
        };
        let empty = ExitCode::from(4);
        assert_eq!(read(&["list", "--json"], empty), "[]\n");
        assert!(read(&["log"], empty).is_empty());
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("env"), "KEY=private-value\n").unwrap();
        let mut ledger = Ledger::load(&dir).unwrap();
        let generation = ledger.reserve().unwrap();
        ledger
            .record(Entry {
                name: "KEY".into(),
                device: DeviceId("one".into()),
                dest: "env".into(),
                workspace: None,
                worktree: None,
                generation,
                written: 11,
            })
            .unwrap();
        let rows: Value =
            serde_json::from_str(&read(&["list", "--json"], ExitCode::SUCCESS)).unwrap();
        assert_eq!(
            rows,
            serde_json::json!([{
                "name": "KEY", "device": "one", "target": {"kind":"computer"},
                "dest": "env", "time": 11, "generation": 1
            }])
        );
        assert!(read(&["list"], ExitCode::SUCCESS).contains("KEY"));
        for (device, time) in [("one", 10), ("one", 11), ("two", 12)] {
            audit::append(
                &dir,
                &audit::Event {
                    time,
                    action: "deliver",
                    name: "KEY",
                    device,
                    target: &Target::Computer,
                    dest: "env",
                    request: None,
                    result: "written",
                },
            );
        }
        let rows: Vec<Value> = serde_json::from_str(&read(
            &["log", "--from", "one", "--since", "11", "--json"],
            ExitCode::SUCCESS,
        ))
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["time"], 11);
        assert_eq!(read(&["log", "--since", "13", "--json"], empty), "[]\n");
        assert!(read(&["log", "--from", "missing"], empty).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn exec_passes_arguments_and_runs_even_without_a_readable_file() {
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("vault");
        let run = |test| {
            let cmd = command(state.path(), &["exec", "--", "sh", "-c", test, "--json"]);
            let Action::Exec { program, args } = cmd.action else {
                panic!("not exec")
            };
            let output = child(Some(&dir), &program, &args).output().unwrap();
            assert!(output.status.success());
            assert!(output.stdout.is_empty() && output.stderr.is_empty());
        };
        let absent = "test -z \"$SHEPRD_TEST_VAULT_KEY\" && test \"$0\" = --json";
        run(absent);
        std::fs::create_dir(&dir).unwrap();
        env_file::upsert(
            &dir,
            "SHEPRD_TEST_VAULT_KEY",
            &sheprd_credentials::writer::SecretValue::new("a\nb=c".into()).unwrap(),
        )
        .unwrap();
        run("test \"$SHEPRD_TEST_VAULT_KEY\" = 'a\nb=c' && test \"$0\" = --json");
        std::fs::write(dir.join("env"), [0xff]).unwrap();
        run(absent);
    }

    #[test]
    fn malformed_arguments_are_rejected() {
        for args in [
            &["exec", "--"][..],
            &["log", "--since", "bad"],
            &["list", "--from", "one"],
        ] {
            assert!(parse(args.iter().map(OsString::from)).is_err());
        }
    }
}
