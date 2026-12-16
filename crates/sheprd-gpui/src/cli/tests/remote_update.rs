//! `update install [--confirmed]` and `host update [HOST]`: updating Sheprd
//! on this machine from its dialog, or on another from this app's.
use super::*;
use control::{ControlCommand, HostCommand, UpdateCommand};

fn command(args: &[&str]) -> Result<ControlCommand, CliError> {
    match LaunchOptions::parse(args.iter().copied()) {
        Ok(LaunchOptions {
            mode: LaunchMode::Control(invocation),
            ..
        }) => Ok(invocation.command),
        Ok(other) => panic!("update parsed as {:?}", other.mode),
        Err(error) => Err(error),
    }
}

#[test]
fn update_install_is_unconfirmed_unless_said() {
    assert_eq!(
        command(&["update", "install"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Install { confirmed: false })
    );
    assert_eq!(
        command(&["update", "install", "--confirmed", "--json"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Install { confirmed: true })
    );
    assert_eq!(
        command(&["update"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Status)
    );
    assert_eq!(
        command(&["update", "clis"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Clis {
            run: false,
            agent: None,
        })
    );
    assert_eq!(
        command(&["update", "clis", "status", "--json"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Clis {
            run: false,
            agent: None,
        })
    );
    assert_eq!(
        command(&["update", "clis", "run"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Clis {
            run: true,
            agent: None,
        })
    );
    assert_eq!(
        command(&["update", "clis", "run", "codex"]).unwrap(),
        ControlCommand::Update(UpdateCommand::Clis {
            run: true,
            agent: Some("codex".into()),
        })
    );
    assert!(matches!(
        command(&["update", "clis", "run", "not-an-agent"]),
        Err(CliError::InvalidValue("AGENT"))
    ));
}

#[test]
fn host_setup_opens_its_window() {
    assert_eq!(
        command(&["host", "setup"]).unwrap(),
        ControlCommand::Host(HostCommand::Setup)
    );
}

#[test]
fn host_update_names_a_host_or_the_callers() {
    assert_eq!(
        command(&["host", "update", "studio"]).unwrap(),
        ControlCommand::Host(HostCommand::Update(Some("studio".into())))
    );
    assert_eq!(
        command(&["host", "update"]).unwrap(),
        ControlCommand::Host(HostCommand::Update(None))
    );
    assert_eq!(
        command(&["host", "update", "--all"]).unwrap(),
        ControlCommand::Host(HostCommand::UpdateAll)
    );
    assert!(matches!(
        command(&["host", "update", "--all", "studio"]),
        Err(CliError::MissingArgument { .. })
    ));
}
