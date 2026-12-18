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
            let screenshot_path = match &command {
                ControlCommand::Machine(MachineCommand::Screenshot { path, .. }) => Some(path),
                ControlCommand::Machine(MachineCommand::On { command, .. }) => {
                    match command.as_ref() {
                        MachineCommand::Screenshot { path, .. } => Some(path),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(path) = screenshot_path {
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
    assert!(matches!(
        build(
            "machine_scroll",
            json!({ "x": 1, "y": 1, "delta_x": 0, "delta_y": 0 })
        ),
        Err(Error::Type {
            name: "delta_y",
            ..
        })
    ));
    assert!(matches!(
        build("machine_scroll", json!({ "x": 1, "y": 1, "delta_y": 101 })),
        Err(Error::Range {
            name: "delta_y",
            ..
        })
    ));
    assert!(matches!(
        build("machine_wait", json!({ "timeout_seconds": 0 })),
        Err(Error::Range {
            name: "timeout_seconds",
            ..
        })
    ));
}

#[test]
fn scroll_drag_move_and_host_tools_scale_and_release_per_host_and_name() {
    let (mut handler, ran, machines) = recording(|_| done());
    // Claim both local `dev` and remote `dev` on `studio`.
    assert!(
        !handler
            .call(call("machine_claim", json!({ "name": "dev" })))
            .unwrap()
            .is_error
    );
    assert!(
        !handler
            .call(call(
                "machine_claim",
                json!({ "name": "dev", "host": "studio" })
            ))
            .unwrap()
            .is_error
    );
    // Take a 2560x1600 screenshot on `studio` (scale 2.0) — local `dev` has no scale yet!
    let shot = handler
        .call(call(
            "machine_screenshot",
            json!({ "name": "dev", "host": "studio" }),
        ))
        .unwrap();
    assert!(!shot.is_error, "{shot:?}");
    assert_eq!(structured(&shot)["width"], 1280);

    // Remote scroll, drag, move all scale by 2.0.
    handler
        .call(call(
            "machine_scroll",
            json!({ "name": "dev", "host": "studio", "x": 100, "y": 50, "delta_x": -2, "delta_y": 3 }),
        ))
        .unwrap();
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "studio".into(),
            command: Box::new(MachineCommand::Scroll {
                name: "dev".into(),
                x: 200,
                y: 100,
                delta_x: -2,
                delta_y: 3,
            }),
        })
    );
    handler
        .call(call(
            "machine_drag",
            json!({ "name": "dev", "host": "studio", "from_x": 10, "from_y": 20, "to_x": 30, "to_y": 40, "button": "right" }),
        ))
        .unwrap();
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "studio".into(),
            command: Box::new(MachineCommand::Drag {
                name: "dev".into(),
                from_x: 20,
                from_y: 40,
                to_x: 60,
                to_y: 80,
                button: MachineButton::Right,
            }),
        })
    );
    handler
        .call(call(
            "machine_move",
            json!({ "name": "dev", "host": "studio", "x": 25, "y": 35 }),
        ))
        .unwrap();
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "studio".into(),
            command: Box::new(MachineCommand::Move {
                name: "dev".into(),
                x: 50,
                y: 70,
            }),
        })
    );
    // Local `dev` is unaffected by `studio`'s screenshot scale.
    handler
        .call(call(
            "machine_move",
            json!({ "name": "dev", "x": 25, "y": 35 }),
        ))
        .unwrap();
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::Move {
            name: "dev".into(),
            x: 25,
            y: 35,
        })
    );
    // `machine_wait` forwards host and timeout cleanly.
    handler
        .call(call(
            "machine_wait",
            json!({ "name": "dev", "host": "studio", "timeout_seconds": 15 }),
        ))
        .unwrap();
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "studio".into(),
            command: Box::new(MachineCommand::Wait {
                name: "dev".into(),
                timeout: 15,
            }),
        })
    );
    // Disconnect releases BOTH local `dev` and remote `studio`/`dev`.
    let released = Ran::default();
    let record = Rc::clone(&released);
    release(&machines, |command, context: &Context| {
        record.borrow_mut().push((command, context.window));
        done()
    });
    assert_eq!(
        released.borrow().as_slice(),
        [
            (
                ControlCommand::Machine(MachineCommand::Release { name: "dev".into() }),
                None
            ),
            (
                ControlCommand::Machine(MachineCommand::On {
                    host: "studio".into(),
                    command: Box::new(MachineCommand::Release { name: "dev".into() }),
                }),
                None
            ),
        ]
    );
}

#[test]
fn host_aliases_and_label_case_resolve_to_one_stable_id_for_scales_and_claims() {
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
            if matches!(
                command,
                ControlCommand::Host(crate::cli::control::HostCommand::List)
            ) {
                return Output::data(
                    "Mac Studio",
                    &json!([{ "id": "ep-studio", "label": "Mac Studio" }]),
                );
            }
            if let ControlCommand::Machine(MachineCommand::On { command, .. }) = &command
                && let MachineCommand::Screenshot { path, .. } = command.as_ref()
            {
                image::RgbImage::new(2560, 1600)
                    .save_with_format(path, image::ImageFormat::Png)
                    .unwrap();
            }
            record.borrow_mut().push((command, context.window));
            done()
        },
    );
    let machines = Rc::clone(&handler.machines);

    // Claim via label, screenshot via different-case label, click via endpoint ID.
    assert!(
        !handler
            .call(call(
                "machine_claim",
                json!({ "name": "dev", "host": "Mac Studio" })
            ))
            .unwrap()
            .is_error
    );
    assert!(
        !handler
            .call(call(
                "machine_screenshot",
                json!({ "name": "dev", "host": "mac studio" })
            ))
            .unwrap()
            .is_error
    );
    assert!(
        !handler
            .call(call(
                "machine_click",
                json!({ "name": "dev", "host": "ep-studio", "x": 100, "y": 50 })
            ))
            .unwrap()
            .is_error
    );
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "ep-studio".into(),
            command: Box::new(MachineCommand::Click {
                name: "dev".into(),
                x: 200,
                y: 100,
                button: MachineButton::Left,
                count: 1,
            }),
        })
    );

    // After disabling `mcp_machines`, releasing via any alias still resolves
    // to the canonical ID and succeeds.
    switches.borrow_mut().machines = false;
    assert!(
        !handler
            .call(call(
                "machine_release",
                json!({ "name": "dev", "host": "MAC STUDIO" })
            ))
            .unwrap()
            .is_error
    );
    assert_eq!(
        last(&ran),
        ControlCommand::Machine(MachineCommand::On {
            host: "ep-studio".into(),
            command: Box::new(MachineCommand::Release { name: "dev".into() }),
        })
    );
    assert!(!machines.borrow().has_claimed());
}
