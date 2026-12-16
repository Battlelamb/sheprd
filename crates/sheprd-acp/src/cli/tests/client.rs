use sheprd_daemon::protocol::BootPolicy;

use super::*;
use crate::terminal_ux::{
    CaptureOptions, ClientCommand, KillOptions, NewOptions, NewTarget, PinOptions, SendOptions,
    SshOptions, WaitCondition, WaitOptions,
};

#[test]
fn parses_attach_and_ls_subcommands() {
    assert_eq!(
        parse(args(&["a"])).unwrap(),
        Parsed::Client(ClientCommand::Attach {
            target: None,
            state_dir: None,
        })
    );
    assert_eq!(
        parse(args(&["attach", "dev-shell", "--state-dir", "/tmp/d"])).unwrap(),
        Parsed::Client(ClientCommand::Attach {
            target: Some("dev-shell".to_owned()),
            state_dir: Some(PathBuf::from("/tmp/d")),
        })
    );
    assert_eq!(
        parse(args(&["ls", "--json", "--state-dir", "/tmp/d"])).unwrap(),
        Parsed::Client(ClientCommand::Ls {
            json: true,
            state_dir: Some(PathBuf::from("/tmp/d")),
        })
    );
}

#[test]
fn parses_new_for_shell_and_agents() {
    assert_eq!(
        parse(args(&[
            "new",
            "sh",
            "--cwd",
            "/repo",
            "--label",
            "dev",
            "--no-attach",
            "--json",
            "--",
            "/bin/sh",
            "-l",
        ]))
        .unwrap(),
        Parsed::Client(ClientCommand::New(NewOptions {
            target: NewTarget::Shell,
            cwd: Some(PathBuf::from("/repo")),
            label: Some("dev".to_owned()),
            no_attach: true,
            json: true,
            state_dir: None,
            argv: vec!["/bin/sh".to_owned(), "-l".to_owned()],
        }))
    );

    assert_eq!(
        parse(args(&["new", "claude", "--label", "auth-fix"])).unwrap(),
        Parsed::Client(ClientCommand::New(NewOptions {
            target: NewTarget::Chat(Agent::Claude),
            cwd: None,
            label: Some("auth-fix".to_owned()),
            no_attach: false,
            json: false,
            state_dir: None,
            argv: Vec::new(),
        }))
    );

    // Default target is shell when omitted.
    assert_eq!(
        parse(args(&["new"])).unwrap(),
        Parsed::Client(ClientCommand::New(NewOptions {
            target: NewTarget::Shell,
            cwd: None,
            label: None,
            no_attach: false,
            json: false,
            state_dir: None,
            argv: Vec::new(),
        }))
    );
}

#[test]
fn parses_capture_send_wait_kill_pin_and_ssh() {
    assert_eq!(
        parse(args(&[
            "capture",
            "t-123",
            "--lines",
            "40",
            "--max-bytes",
            "8192",
            "--json",
        ]))
        .unwrap(),
        Parsed::Client(ClientCommand::Capture(CaptureOptions {
            target: "t-123".to_owned(),
            lines: Some(40),
            max_bytes: Some(8192),
            json: true,
            state_dir: None,
        }))
    );

    assert_eq!(
        parse(args(&["send", "t-123", "echo", "hello", "--json"])).unwrap(),
        Parsed::Client(ClientCommand::Send(SendOptions {
            target: "t-123".to_owned(),
            text: "echo hello".to_owned(),
            no_newline: false,
            json: true,
            state_dir: None,
        }))
    );

    assert_eq!(
        parse(args(&[
            "wait",
            "t-123",
            "--until",
            "blocked",
            "--timeout",
            "15",
            "--json",
        ]))
        .unwrap(),
        Parsed::Client(ClientCommand::Wait(WaitOptions {
            target: "t-123".to_owned(),
            until: WaitCondition::Blocked,
            timeout_secs: Some(15),
            json: true,
            state_dir: None,
        }))
    );

    assert_eq!(
        parse(args(&["kill", "t-123", "--json"])).unwrap(),
        Parsed::Client(ClientCommand::Kill(KillOptions {
            target: "t-123".to_owned(),
            delete: false,
            json: true,
            state_dir: None,
        }))
    );

    assert_eq!(
        parse(args(&["pin", "t-123", "--policy", "auto", "--json"])).unwrap(),
        Parsed::Client(ClientCommand::Pin(PinOptions {
            target: "t-123".to_owned(),
            policy: BootPolicy::AutoRestart,
            json: true,
            state_dir: None,
        }))
    );
    assert_eq!(
        parse(args(&["pin", "t-123", "--policy", "confirm"])).unwrap(),
        Parsed::Client(ClientCommand::Pin(PinOptions {
            target: "t-123".to_owned(),
            policy: BootPolicy::Confirm,
            json: false,
            state_dir: None,
        }))
    );
    assert_eq!(
        parse(args(&["pin", "t-123", "--policy", "shell"])).unwrap(),
        Parsed::Client(ClientCommand::Pin(PinOptions {
            target: "t-123".to_owned(),
            policy: BootPolicy::Shell,
            json: false,
            state_dir: None,
        }))
    );

    assert_eq!(
        parse(args(&[
            "ssh",
            "devbox",
            "api",
            "--ssh-arg",
            "-p",
            "--ssh-arg",
            "2222",
        ]))
        .unwrap(),
        Parsed::Client(ClientCommand::Ssh(SshOptions {
            host: "devbox".to_owned(),
            target: Some("api".to_owned()),
            ssh_args: vec!["-p".to_owned(), "2222".to_owned()],
        }))
    );
}

#[test]
fn rejects_missing_required_arguments_on_client_commands() {
    assert_eq!(
        parse(args(&["capture"])),
        Err(Error::MissingValue("capture ID"))
    );
    assert_eq!(
        parse(args(&["send", "t-1"])),
        Err(Error::MissingValue("send TEXT"))
    );
    assert_eq!(
        parse(args(&["wait", "t-1"])),
        Err(Error::MissingValue("--until"))
    );
    assert_eq!(parse(args(&["kill"])), Err(Error::MissingValue("kill ID")));
    assert_eq!(
        parse(args(&["pin", "t-1"])),
        Err(Error::MissingValue("--policy"))
    );
    assert_eq!(parse(args(&["ssh"])), Err(Error::MissingValue("ssh HOST")));
    assert_eq!(parse(args(&["ls", "--help"])).unwrap(), Parsed::Help);
}
