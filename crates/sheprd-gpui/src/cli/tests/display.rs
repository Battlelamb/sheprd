use super::*;
use control::{ControlCommand, DisplayCommand};

fn parse(args: &[&str]) -> DisplayCommand {
    let parsed = LaunchOptions::parse(args.iter().copied()).unwrap();
    let LaunchMode::Control(inv) = parsed.mode else {
        panic!("expected control mode");
    };
    let ControlCommand::Display(cmd) = inv.command else {
        panic!("expected display command");
    };
    cmd
}

#[test]
fn parses_display_list_open_close_and_screenshot() {
    assert_eq!(parse(&["display"]), DisplayCommand::List { host: None });
    assert_eq!(
        parse(&["display", "list", "--host", "linux-dev", "--json"]),
        DisplayCommand::List {
            host: Some("linux-dev".into())
        }
    );
    assert_eq!(
        parse(&[
            "display",
            "open",
            "android:emulator-5554",
            "--pane",
            "p-1",
            "--host",
            "linux-dev"
        ]),
        DisplayCommand::Open {
            target: "android:emulator-5554".into(),
            pane: Some("p-1".into()),
            host: Some("linux-dev".into()),
        }
    );
    assert_eq!(
        parse(&["display", "close", "--pane", "p-1"]),
        DisplayCommand::Close {
            pane: Some("p-1".into())
        }
    );
    assert_eq!(
        parse(&[
            "display",
            "screenshot",
            "android:R3CT10ABCDE",
            "/tmp/out.jpg",
            "--host",
            "linux-dev",
            "--width",
            "960"
        ]),
        DisplayCommand::Screenshot {
            target: "android:R3CT10ABCDE".into(),
            path: "/tmp/out.jpg".into(),
            host: Some("linux-dev".into()),
            width: Some(960),
        }
    );
    assert!(LaunchOptions::parse(["display", "bogus"]).is_err());
}

#[test]
fn parses_recording_actions_and_rejects_ambiguous_viewers() {
    use sheprd_control_protocol::protocol::display::{RecordAction, RecordViewer};
    for (verb, action) in [
        ("start", RecordAction::Start),
        ("stop", RecordAction::Stop),
        ("status", RecordAction::Status),
    ] {
        assert_eq!(
            parse(&[
                "display",
                "record",
                verb,
                "--machine",
                "--pane",
                "core:t1",
                "--json"
            ]),
            DisplayCommand::Record {
                action,
                viewer: RecordViewer::Chat {
                    pane: Some("core:t1".into()),
                    machine: true
                },
            }
        );
        assert_eq!(
            parse(&["display", "record", verb, "--tab", "9"]),
            DisplayCommand::Record {
                action,
                viewer: RecordViewer::Tab { id: 9 },
            }
        );
    }
    assert!(LaunchOptions::parse(["display", "record", "toggle"]).is_err());
    assert!(
        LaunchOptions::parse(["display", "record", "start", "--tab", "1", "--machine"]).is_err()
    );
    assert!(
        LaunchOptions::parse(["display", "record", "start", "--tab", "1", "--pane", "p"]).is_err()
    );
}
