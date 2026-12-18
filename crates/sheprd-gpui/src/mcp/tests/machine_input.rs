use super::*;
use crate::cli::control::{ExecCommand, MachineButton, MachineCommand, MachineModifier};
use crate::control::protocol::tabs::MAX_MACHINE_TYPE_CHARS;

/// What a handler with every switch on was asked, answering each command
/// with `answer`, and a screenshot with a 2560x1600 PNG.
fn recording(
    answer: impl Fn(&ControlCommand) -> crate::Result<Output> + 'static,
) -> (impl Handler, Ran, Rc<RefCell<Machines>>) {
    let ran = Ran::default();
    let record = Rc::clone(&ran);
    let handler = Sheprd::new(
        || Switches {
            mcp: true,
            machines: true,
        },
        move |command: ControlCommand, context: &Context| {
            if let ControlCommand::Machine(MachineCommand::Screenshot { path, .. }) = &command {
                image::RgbImage::new(2560, 1600)
                    .save_with_format(path, image::ImageFormat::Png)
                    .unwrap();
            }
            let answered = answer(&command);
            record.borrow_mut().push((command, context.window));
            answered
        },
    );
    let machines = Rc::clone(&handler.machines);
    (handler, ran, machines)
}

fn last(ran: &Ran) -> ControlCommand {
    ran.borrow().last().unwrap().0.clone()
}

#[test]
fn a_click_lands_where_the_clients_last_screenshot_showed_it() {
    let (mut handler, ran, _) = recording(|_| done());
    let click = || call("machine_click", json!({ "name": "dev", "x": 100, "y": 51 }));
    // Before any screenshot, coordinates are the screen's.
    assert!(!handler.call(click()).unwrap().is_error);
    assert!(matches!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::Click { x: 100, y: 51, .. })
    ));
    let shot = handler
        .call(call("machine_screenshot", json!({ "name": "dev" })))
        .unwrap();
    assert_eq!(structured(&shot)["width"], 1280);
    assert!(!handler.call(click()).unwrap().is_error);
    assert!(matches!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::Click { x: 200, y: 102, .. })
    ));
    // Another machine's screenshot says nothing about this one.
    handler
        .call(call(
            "machine_click",
            json!({ "name": "other", "x": 100, "y": 51 }),
        ))
        .unwrap();
    assert!(matches!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::Click { x: 100, y: 51, .. })
    ));
}

#[test]
fn machines_still_reserved_when_the_client_leaves_are_released() {
    let refuse_b = |command: &ControlCommand| match command {
        ControlCommand::Machine(MachineCommand::Claim { name, .. }) if name == "b" => {
            Ok(Output::message("busy").failed())
        }
        _ => done(),
    };
    let (mut handler, ran, machines) = recording(refuse_b);
    for name in ["a", "b", "c"] {
        handler
            .call(call("machine_claim", json!({ "name": name })))
            .unwrap();
    }
    handler
        .call(call("machine_release", json!({ "name": "c" })))
        .unwrap();
    ran.borrow_mut().clear();
    let released = Ran::default();
    let record = Rc::clone(&released);
    release(&machines, |command, context: &Context| {
        assert_eq!(crate::control::relay(), Some(via(None)));
        record.borrow_mut().push((command, context.window));
        done()
    });
    assert_eq!(
        released.borrow().as_slice(),
        [(
            ControlCommand::Machine(MachineCommand::Release { name: "a".into() }),
            None
        )]
    );
    assert_eq!(crate::control::relay(), None);
}

#[test]
fn disabling_switches_mid_session_still_allows_releasing_owned_claims() {
    let switches = Rc::new(RefCell::new(Switches {
        mcp: true,
        machines: true,
    }));
    let read_switches = Rc::clone(&switches);
    let ran = Ran::default();
    let record = Rc::clone(&ran);
    let mut handler = Sheprd::new(
        move || *read_switches.borrow(),
        move |command: ControlCommand, context: &Context| {
            record.borrow_mut().push((command, context.window));
            done()
        },
    );
    assert!(
        !handler
            .call(call("machine_claim", json!({ "name": "dev" })))
            .unwrap()
            .is_error
    );
    assert!(
        !handler
            .call(call("machine_claim", json!({ "name": "two" })))
            .unwrap()
            .is_error
    );
    ran.borrow_mut().clear();

    // Turning off `mcp_machines` refuses clicks and unclaimed releases,
    // but still lets the client release its own claimed machine.
    switches.borrow_mut().machines = false;
    assert!(
        handler
            .call(call(
                "machine_click",
                json!({ "name": "dev", "x": 1, "y": 1 })
            ))
            .unwrap()
            .is_error
    );
    assert!(
        handler
            .call(call("machine_release", json!({ "name": "unclaimed" })))
            .unwrap()
            .is_error
    );
    assert!(ran.borrow().is_empty());
    assert!(
        !handler
            .call(call("machine_release", json!({ "name": "dev" })))
            .unwrap()
            .is_error
    );
    assert_eq!(
        ran.borrow().as_slice(),
        [(
            ControlCommand::Machine(MachineCommand::Release { name: "dev".into() }),
            None
        )]
    );
    ran.borrow_mut().clear();

    // Turning off `mcp` altogether still lets the client release its remaining claim.
    switches.borrow_mut().mcp = false;
    assert!(
        handler
            .call(call("machine_release", json!({ "name": "dev" })))
            .unwrap()
            .is_error
    );
    assert!(
        !handler
            .call(call("machine_release", json!({ "name": "two" })))
            .unwrap()
            .is_error
    );
    assert_eq!(
        ran.borrow().as_slice(),
        [(
            ControlCommand::Machine(MachineCommand::Release { name: "two".into() }),
            None
        )]
    );
}

#[test]
fn every_request_carries_this_processs_session() {
    let (mut handler, _, _) = recording(|_| {
        assert_eq!(
            crate::control::relay(),
            Some(Via::Mcp {
                client: Some("Test Client".into()),
                session: Some(session().into()),
            })
        );
        done()
    });
    handler.call(call("machine_list", json!({}))).unwrap();
    assert!(
        Via::Mcp {
            client: None,
            session: Some(session().into())
        }
        .is_valid()
    );
    assert_eq!(session(), session());
    crate::control::relay_as(None);
}

#[test]
fn input_tools_become_the_machine_commands() {
    assert_eq!(
        build(
            "machine_click",
            json!({ "x": 3, "y": 4, "button": "right", "count": 2 })
        )
        .unwrap(),
        ControlCommand::Machine(MachineCommand::Click {
            name: "default".into(),
            x: 3,
            y: 4,
            button: MachineButton::Right,
            count: 2,
        })
    );
    assert_eq!(
        build(
            "machine_key",
            json!({ "name": "dev", "key": "Cmd+Shift+4" })
        )
        .unwrap(),
        ControlCommand::Machine(MachineCommand::Key {
            name: "dev".into(),
            key: "4".into(),
            modifiers: vec![MachineModifier::Cmd, MachineModifier::Shift],
        })
    );
    assert_eq!(
        build(
            "machine_exec",
            json!({ "command": ["/bin/sh", "-c", "ls"], "cwd": "~/" })
        )
        .unwrap(),
        ControlCommand::Machine(MachineCommand::Exec(ExecCommand {
            device: "default".into(),
            command: vec!["/bin/sh".into(), "-c".into(), "ls".into()],
            cwd: Some("~/".into()),
            timeout: 120,
        }))
    );
    assert_eq!(
        build(
            "machine_claim",
            json!({ "name": "dev", "wait_seconds": 30 })
        )
        .unwrap(),
        ControlCommand::Machine(MachineCommand::Claim {
            name: "dev".into(),
            wait: 30,
        })
    );
}

#[test]
fn input_outside_its_bounds_is_refused() {
    assert!(matches!(
        build("machine_key", json!({ "key": "cmd+" })),
        Err(Error::Type { name: "key", .. })
    ));
    assert!(matches!(
        build("machine_key", json!({ "key": "super+q" })),
        Err(Error::Type { name: "key", .. })
    ));
    assert!(matches!(
        build(
            "machine_type",
            json!({ "text": "é".repeat(MAX_MACHINE_TYPE_CHARS + 1) })
        ),
        Err(Error::TooLong { name: "text", .. })
    ));
    assert!(
        build(
            "machine_type",
            json!({ "text": "é".repeat(MAX_MACHINE_TYPE_CHARS) })
        )
        .is_ok()
    );
    assert!(matches!(
        build("machine_exec", json!({ "command": [] })),
        Err(Error::Missing { name: "command" })
    ));
    assert!(matches!(
        build("machine_exec", json!({ "command": "ls" })),
        Err(Error::Type {
            name: "command",
            ..
        })
    ));
    assert!(matches!(
        build("machine_click", json!({ "x": 1, "y": 1, "count": 4 })),
        Err(Error::Range { name: "count", .. })
    ));
    assert!(matches!(
        build(
            "machine_click",
            json!({ "x": 1, "y": 1, "button": "middle" })
        ),
        Err(Error::Choice { name: "button", .. })
    ));
}
