use super::*;
use control::{ControlCommand, ExecCommand, MachineButton, MachineCommand, MachineModifier};

fn command(args: &[&str]) -> ControlCommand {
    match LaunchOptions::parse(args.iter().copied()).unwrap().mode {
        LaunchMode::Control(invocation) => invocation.command,
        mode => panic!("not a control command: {mode:?}"),
    }
}

fn machine(args: &[&str]) -> MachineCommand {
    match command(args) {
        ControlCommand::Machine(command) => command,
        command => panic!("not a machine command: {command:?}"),
    }
}

#[test]
fn machine_exec_takes_the_command_after_the_dashes() {
    assert_eq!(
        machine(&[
            "machine",
            "exec",
            "vm",
            "--timeout",
            "30",
            "--cwd",
            "~/app",
            "--",
            "make",
            "test"
        ]),
        MachineCommand::Exec(ExecCommand {
            device: "vm".to_owned(),
            command: vec!["make".to_owned(), "test".to_owned()],
            cwd: Some("~/app".to_owned()),
            timeout: 30,
        })
    );
}

#[test]
fn machine_exec_without_a_command_is_refused() {
    assert!(LaunchOptions::parse(["machine", "exec", "vm"]).is_err());
}

#[test]
fn machine_click_takes_a_point_and_a_button() {
    assert_eq!(
        machine(&["machine", "click", "vm", "120", "45"]),
        MachineCommand::Click {
            name: "vm".to_owned(),
            x: 120,
            y: 45,
            button: MachineButton::Left,
            count: 1,
        }
    );
    assert_eq!(
        machine(&["machine", "click", "--right", "--double", "vm", "1", "2"]),
        MachineCommand::Click {
            name: "vm".to_owned(),
            x: 1,
            y: 2,
            button: MachineButton::Right,
            count: 2,
        }
    );
    assert!(LaunchOptions::parse(["machine", "click", "vm", "-1", "2"]).is_err());
}

#[test]
fn machine_key_reads_a_combination() {
    assert_eq!(
        machine(&["machine", "key", "vm", "Cmd+Shift+4"]),
        MachineCommand::Key {
            name: "vm".to_owned(),
            key: "4".to_owned(),
            modifiers: vec![MachineModifier::Cmd, MachineModifier::Shift],
        }
    );
    assert_eq!(
        machine(&["machine", "key", "vm", "return"]),
        MachineCommand::Key {
            name: "vm".to_owned(),
            key: "return".to_owned(),
            modifiers: Vec::new(),
        }
    );
    for bad in ["cmd+", "hyper+a", ""] {
        assert!(
            LaunchOptions::parse(["machine", "key", "vm", bad]).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn machine_type_and_screenshot_and_agent_take_their_words() {
    assert_eq!(
        machine(&["machine", "type", "vm", "hello there"]),
        MachineCommand::Type {
            name: "vm".to_owned(),
            text: "hello there".to_owned(),
        }
    );
    assert_eq!(
        machine(&["machine", "screenshot", "vm", "shot.png"]),
        MachineCommand::Screenshot {
            name: "vm".to_owned(),
            path: "shot.png".into(),
        }
    );
    assert_eq!(
        machine(&["machine", "agent", "vm"]),
        MachineCommand::Agent {
            name: "vm".to_owned()
        }
    );
}

#[test]
fn machine_scroll_drag_move_and_wait_parse_including_negative_deltas_and_host() {
    assert_eq!(
        machine(&["machine", "scroll", "vm", "100", "200", "0", "-5"]),
        MachineCommand::Scroll {
            name: "vm".to_owned(),
            x: 100,
            y: 200,
            delta_x: 0,
            delta_y: -5,
        }
    );
    assert_eq!(
        machine(&[
            "machine", "--host", "studio", "scroll", "vm", "50", "60", "-3", "4"
        ]),
        MachineCommand::On {
            host: "studio".to_owned(),
            command: Box::new(MachineCommand::Scroll {
                name: "vm".to_owned(),
                x: 50,
                y: 60,
                delta_x: -3,
                delta_y: 4,
            }),
        }
    );
    assert!(LaunchOptions::parse(["machine", "scroll", "vm", "10", "20", "0", "0"]).is_err());
    assert!(LaunchOptions::parse(["machine", "scroll", "vm", "10", "20", "0", "101"]).is_err());
    assert_eq!(
        machine(&["machine", "drag", "--right", "vm", "10", "20", "300", "400"]),
        MachineCommand::Drag {
            name: "vm".to_owned(),
            from_x: 10,
            from_y: 20,
            to_x: 300,
            to_y: 400,
            button: MachineButton::Right,
        }
    );
    assert_eq!(
        machine(&["machine", "move", "vm", "320", "240"]),
        MachineCommand::Move {
            name: "vm".to_owned(),
            x: 320,
            y: 240,
        }
    );
    assert_eq!(
        machine(&["machine", "wait", "vm"]),
        MachineCommand::Wait {
            name: "vm".to_owned(),
            timeout: 10,
        }
    );
    assert_eq!(
        machine(&[
            "machine",
            "--host",
            "studio",
            "wait",
            "vm",
            "--timeout",
            "25"
        ]),
        MachineCommand::On {
            host: "studio".to_owned(),
            command: Box::new(MachineCommand::Wait {
                name: "vm".to_owned(),
                timeout: 25,
            }),
        }
    );
}

#[test]
fn machine_setup_opens_the_guide_for_a_name_or_the_default() {
    assert_eq!(
        machine(&["machine", "setup", "review-bot"]),
        MachineCommand::Setup {
            name: "review-bot".into()
        }
    );
    assert_eq!(
        machine(&["machine", "setup"]),
        MachineCommand::Setup {
            name: "default".into()
        }
    );
}

#[test]
fn machine_reservation_commands_parse_and_bound_waits() {
    assert_eq!(
        machine(&["machine", "claim", "one", "--wait", "60"]),
        MachineCommand::Claim {
            name: "one".into(),
            wait: 60
        }
    );
    assert_eq!(
        machine(&["machine", "claim", "one"]),
        MachineCommand::Claim {
            name: "one".into(),
            wait: 0
        }
    );
    assert_eq!(
        machine(&["machine", "release", "one"]),
        MachineCommand::Release { name: "one".into() }
    );
    for seconds in ["0", "601", "oops"] {
        assert!(LaunchOptions::parse(["machine", "claim", "one", "--wait", seconds]).is_err());
    }
}
