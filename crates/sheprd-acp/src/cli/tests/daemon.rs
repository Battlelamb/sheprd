use super::*;

use crate::daemon::Command;

#[test]
fn daemon_subcommands_parse_cleanly() {
    assert_eq!(
        parse(args(&["daemon"])).unwrap(),
        Parsed::Daemon(Command::Serve {
            state_dir: None,
            auto_continue_on_reboot: true,
        })
    );
    assert_eq!(
        parse(args(&[
            "daemon",
            "serve",
            "--state-dir",
            "/tmp/sd",
            "--no-auto-continue"
        ]))
        .unwrap(),
        Parsed::Daemon(Command::Serve {
            state_dir: Some(PathBuf::from("/tmp/sd")),
            auto_continue_on_reboot: false,
        })
    );
    assert_eq!(
        parse(args(&["daemon", "status", "--json"])).unwrap(),
        Parsed::Daemon(Command::Status {
            json: true,
            state_dir: None,
        })
    );
    assert_eq!(
        parse(args(&["daemon", "stop", "--state-dir", "/tmp/sd"])).unwrap(),
        Parsed::Daemon(Command::Stop {
            state_dir: Some(PathBuf::from("/tmp/sd")),
        })
    );
    assert_eq!(
        parse(args(&["daemon", "install-service"])).unwrap(),
        Parsed::Daemon(Command::InstallService)
    );
    assert_eq!(
        parse(args(&["daemon", "uninstall-service"])).unwrap(),
        Parsed::Daemon(Command::UninstallService)
    );
    assert_eq!(
        parse(args(&["daemon", "shell-init", "powershell"])).unwrap(),
        Parsed::Daemon(Command::ShellInit(
            crate::daemon::shell_init::ShellKind::PowerShell
        ))
    );
    assert_eq!(
        parse(args(&["daemon", "shell-init", "pwsh"])).unwrap(),
        Parsed::Daemon(Command::ShellInit(
            crate::daemon::shell_init::ShellKind::PowerShell
        ))
    );
    assert_eq!(
        parse(args(&["daemon", "shell-init", "bash"])).unwrap(),
        Parsed::Daemon(Command::ShellInit(
            crate::daemon::shell_init::ShellKind::Bash
        ))
    );
    assert_eq!(
        parse(args(&["daemon", "shell-init", "zsh"])).unwrap(),
        Parsed::Daemon(Command::ShellInit(
            crate::daemon::shell_init::ShellKind::Zsh
        ))
    );
    assert_eq!(
        parse(args(&["daemon", "shell-init", "fish"])).unwrap(),
        Parsed::Daemon(Command::ShellInit(
            crate::daemon::shell_init::ShellKind::Fish
        ))
    );
    assert!(parse(args(&["daemon", "shell-init"])).is_err());
    assert!(parse(args(&["daemon", "shell-init", "cmd"])).is_err());
    assert_eq!(
        parse(args(&["daemon", "shell-init", "--help"])).unwrap(),
        Parsed::Help
    );
    assert_eq!(parse(args(&["daemon", "--help"])).unwrap(), Parsed::Help);
}

#[test]
fn fresh_headless_builtin_chat_accepts_daemon_thread_id() {
    let id = sheprd_chat_protocol::thread::ThreadId::random();
    let options = run(&["--headless", "--thread", &id.to_string(), "claude"]);
    assert_eq!(options.thread, Some(id));
    assert!(options.load.is_none());
    assert!(options.headless);

    // Custom commands still refuse `--thread`, even when headless.
    assert_eq!(
        parse(args(&[
            "--headless",
            "--thread",
            &id.to_string(),
            "--",
            "my-agent"
        ])),
        Err(Error::ThreadWithoutLoad)
    );
}
