use super::*;
use sheprd_backend::TerminalBackend;

fn space(args: &[&str]) -> Result<control::SpaceCommand, ()> {
    let words = std::iter::once("space").chain(args.iter().copied());
    match LaunchOptions::parse(words).map_err(|_| ())?.mode {
        LaunchMode::Control(invocation) => match invocation.command {
            control::ControlCommand::Space(command) => Ok(command),
            other => panic!("not a space command: {other:?}"),
        },
        _ => panic!("control command"),
    }
}

fn absolute(path: &str) -> String {
    std::path::absolute(path)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

#[test]
fn space_create_parses_defaults_and_all_options() {
    assert_eq!(
        space(&["create"]),
        Ok(control::SpaceCommand::Create {
            host: None,
            cwd: None,
            label: None,
            backend: None,
            focus: false,
        })
    );
    assert_eq!(
        space(&[
            "create",
            "/work/app",
            "--label",
            "api",
            "--backend",
            "tmux",
            "--focus",
        ]),
        Ok(control::SpaceCommand::Create {
            host: None,
            cwd: Some(absolute("/work/app")),
            label: Some("api".into()),
            backend: Some(TerminalBackend::Tmux),
            focus: true,
        })
    );
    assert_eq!(
        space(&["create", "--no-focus", "--backend", "herdr-core"]),
        Ok(control::SpaceCommand::Create {
            host: None,
            cwd: None,
            label: None,
            backend: Some(TerminalBackend::Core),
            focus: false,
        })
    );
    assert_eq!(
        space(&["create", "--backend", "herdr"]),
        Ok(control::SpaceCommand::Create {
            host: None,
            cwd: None,
            label: None,
            backend: Some(TerminalBackend::Herdr),
            focus: false,
        })
    );
    assert_eq!(
        space(&["create", "--backend", "sheprd"]),
        Ok(control::SpaceCommand::Create {
            host: None,
            cwd: None,
            label: None,
            backend: Some(TerminalBackend::Sheprd),
            focus: false,
        })
    );
    let options = LaunchOptions::parse(["space", "create", "--json", "--window", "4"]).unwrap();
    let LaunchMode::Control(invocation) = options.mode else {
        panic!("control command")
    };
    assert!(invocation.json);
    assert_eq!(invocation.window, Some(4));
}

#[test]
fn space_create_resolves_relative_dir_and_rejects_invalid_args() {
    let Ok(control::SpaceCommand::Create { cwd, .. }) = space(&["create", "sub"]) else {
        panic!("space create")
    };
    let cwd = cwd.unwrap();
    assert!(std::path::Path::new(&cwd).is_absolute(), "{cwd}");
    assert!(cwd.ends_with("sub"), "{cwd}");

    for args in [
        &["create", "--backend", "t3code"][..],
        &["create", "--backend", "unknown"],
        &["create", "--backend"],
        &["create", "--label", "   "],
        &["create", "--label"],
        &["create", "--focus", "--no-focus"],
        &["create", "dir1", "dir2"],
    ] {
        assert!(space(args).is_err(), "{args:?}");
    }
}

#[test]
fn space_create_names_another_host() {
    assert!(matches!(
        space(&["create", "--host", "studio"]),
        Ok(control::SpaceCommand::Create { host: Some(host), .. }) if host == "studio"
    ));
    assert!(space(&["create", "--host", " "]).is_err());
}
