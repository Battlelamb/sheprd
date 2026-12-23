use super::*;
use control::{
    ChatCommand, ChatPrCommand, ChatRailCommand, ChatRailRun, ChatWatchCommand, ControlCommand,
    Invocation,
};

fn chat(args: &[&str]) -> Result<Invocation, CliError> {
    let mut all = vec!["chat", "pr"];
    all.extend_from_slice(args);
    match LaunchOptions::parse(all)?.mode {
        LaunchMode::Control(invocation) => Ok(invocation),
        mode => panic!("{mode:?}"),
    }
}

fn pr(command: ChatPrCommand) -> ControlCommand {
    ControlCommand::Chat(ChatCommand::PullRequests(command))
}

#[test]
fn chat_pr_lists_by_default_and_adds_an_address() {
    assert_eq!(chat(&[]).unwrap().command, pr(ChatPrCommand::List));
    assert_eq!(chat(&["list"]).unwrap().command, pr(ChatPrCommand::List));
    let url = "https://github.com/o/r/pull/7";
    let added = chat(&["add", url, "--json"]).unwrap();
    assert!(added.json);
    assert_eq!(added.command, pr(ChatPrCommand::Add { url: url.into() }));
}

#[test]
fn chat_pr_refuses_what_is_not_a_pull_request_before_running() {
    assert!(matches!(
        chat(&["add"]),
        Err(CliError::MissingArgument { .. })
    ));
    for bad in [
        "https://github.com/o/r/issues/7",
        "https://gitlab.com/o/r/pull/7",
        "o/r#7",
    ] {
        assert!(
            matches!(chat(&["add", bad]), Err(CliError::InvalidValue("URL"))),
            "{bad}"
        );
    }
    assert!(chat(&["merge", "7"]).is_err());
}

fn watch(args: &[&str]) -> Result<ControlCommand, CliError> {
    let mut all = vec!["chat", "watch"];
    all.extend_from_slice(args);
    match LaunchOptions::parse(all)?.mode {
        LaunchMode::Control(invocation) => Ok(invocation.command),
        mode => panic!("{mode:?}"),
    }
}

#[test]
fn chat_watch_lists_watches_and_stops_one_or_all() {
    let of = |command| ControlCommand::Chat(ChatCommand::Watch(command));
    assert_eq!(watch(&[]).unwrap(), of(ChatWatchCommand::List));
    assert_eq!(watch(&["list"]).unwrap(), of(ChatWatchCommand::List));
    let url = "https://github.com/o/r/pull/7";
    assert_eq!(
        watch(&["pr", url, "--each"]).unwrap(),
        of(ChatWatchCommand::PullRequest {
            url: url.into(),
            each: true
        })
    );
    assert_eq!(
        watch(&["stop", url]).unwrap(),
        of(ChatWatchCommand::Stop {
            url: Some(url.into())
        })
    );
    assert_eq!(
        watch(&["stop"]).unwrap(),
        of(ChatWatchCommand::Stop { url: None })
    );
    assert!(matches!(
        watch(&["pr", "o/r#7"]),
        Err(CliError::InvalidValue("URL"))
    ));
    assert!(matches!(
        watch(&["pr"]),
        Err(CliError::MissingArgument { .. })
    ));
    assert!(watch(&["ci"]).is_err());
}

#[test]
fn chat_rail_run_takes_everything_after_the_dashes_as_the_command() {
    let parse = |args: &[&str]| -> Result<ControlCommand, CliError> {
        let mut all = vec!["chat", "rail", "run"];
        all.extend_from_slice(args);
        match LaunchOptions::parse(all)?.mode {
            LaunchMode::Control(invocation) => Ok(invocation.command),
            mode => panic!("{mode:?}"),
        }
    };
    let run = |run| ControlCommand::Chat(ChatCommand::Rail(ChatRailCommand::Run(run)));
    assert_eq!(
        parse(&["--", "cargo", "test", "--", "--worktree", "--json"]).unwrap(),
        run(ChatRailRun {
            name: None,
            id: "tests".into(),
            title: "Tests".into(),
            worktree: false,
            command: ["cargo", "test", "--", "--worktree", "--json"]
                .map(Into::into)
                .to_vec(),
        })
    );
    assert_eq!(
        parse(&[
            "--name",
            "iOS",
            "--id",
            "ios",
            "--title",
            "Phone",
            "--worktree",
            "--",
            "true"
        ])
        .unwrap(),
        run(ChatRailRun {
            name: Some("iOS".into()),
            id: "ios".into(),
            title: "Phone".into(),
            worktree: true,
            command: vec!["true".into()],
        })
    );
    for missing in [&[][..], &["--"], &["--", ""], &["cargo", "test"]] {
        assert!(
            matches!(parse(missing), Err(CliError::MissingArgument { .. })),
            "{missing:?}"
        );
    }
    assert!(matches!(
        parse(&["--id", "a b", "--", "true"]),
        Err(CliError::InvalidValue("--id"))
    ));
    assert!(parse(&["--cwd", "/tmp", "--", "true"]).is_err());
    assert!(parse(&["extra", "--", "true"]).is_err());
}
