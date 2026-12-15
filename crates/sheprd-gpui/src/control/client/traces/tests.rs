#![allow(clippy::unwrap_used)]

use crate::cli::control::{ControlCommand, TracesCommand, parse};
use std::ffi::OsString;

fn parse_traces(args: &[&str]) -> Result<ControlCommand, crate::cli::CliError> {
    parse(OsString::from("traces"), args.iter().map(OsString::from)).map(|inv| inv.command)
}

#[test]
fn cli_parses_traces_subcommands() {
    assert_eq!(
        parse_traces(&[]).unwrap(),
        ControlCommand::Traces(TracesCommand::Files {
            paths: vec![],
            cwd: None,
            hours: 6,
            limit: 20,
        })
    );
    assert_eq!(
        parse_traces(&[
            "files", "src/a.rs", "src/b.rs", "--hours", "12", "--limit", "5"
        ])
        .unwrap(),
        ControlCommand::Traces(TracesCommand::Files {
            paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            cwd: None,
            hours: 12,
            limit: 5,
        })
    );
    assert_eq!(
        parse_traces(&["--hours", "2", "--cwd", "/work/repo"]).unwrap(),
        ControlCommand::Traces(TracesCommand::Files {
            paths: vec![],
            cwd: Some("/work/repo".into()),
            hours: 2,
            limit: 20,
        })
    );
    assert_eq!(
        parse_traces(&["list", "--all", "--agent", "claude", "--limit", "10"]).unwrap(),
        ControlCommand::Traces(TracesCommand::List {
            cwd: None,
            all: true,
            agent: Some("claude".into()),
            limit: 10,
        })
    );
    assert_eq!(
        parse_traces(&["overlap", "--days", "7", "--agent", "codex"]).unwrap(),
        ControlCommand::Traces(TracesCommand::Overlap {
            days: 7,
            agent: Some("codex".into()),
            host: None,
            at: None,
        })
    );
    assert_eq!(
        parse_traces(&["src/a.rs", "src/b.rs", "--hours", "4"]).unwrap(),
        ControlCommand::Traces(TracesCommand::Files {
            paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            cwd: None,
            hours: 4,
            limit: 20,
        })
    );
    assert!(parse_traces(&["list", "--hours", "3"]).is_err());
    assert!(parse_traces(&["--bogus"]).is_err());
}
