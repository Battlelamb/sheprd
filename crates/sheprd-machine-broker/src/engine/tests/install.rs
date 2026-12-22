#![allow(clippy::expect_used, clippy::panic)]

use super::suite::FakeBackend;
use crate::{BrokerEngine, Error};
use sheprd_machine_broker_client::protocol::{
    InstallInfo, InstallPhase, MachineState, Owner, OwnerKind, Reply, Request,
};
use sheprd_machine_host::progress::Stage;
use std::sync::atomic::Ordering;

fn human() -> Owner {
    Owner::new("menubar", "Menu bar", OwnerKind::Human).expect("owner")
}

fn create(engine: &BrokerEngine<FakeBackend>, name: Option<&str>) -> crate::Result<Reply> {
    engine.handle(Request::CreateLinux {
        owner: human(),
        name: name.map(str::to_owned),
        image: None,
    })
}

fn status_install(engine: &BrokerEngine<FakeBackend>) -> Option<InstallInfo> {
    match engine.handle(Request::Status).expect("status") {
        Reply::Status { install, .. } => install,
        other => panic!("expected status, got {other:?}"),
    }
}

#[test]
fn create_picks_a_free_name_reports_progress_and_clears_once_made() {
    let backend = FakeBackend::default().with_machine("ubuntu", MachineState::Stopped);
    let engine = BrokerEngine::new(backend.clone());
    let Reply::Install {
        install: Some(started),
    } = create(&engine, None).expect("create")
    else {
        panic!("expected install reply");
    };
    assert_eq!(started.machine, "ubuntu-2");
    assert_eq!(started.image, "ubuntu-wayland");

    let install = backend.installs().pop().expect("install begun");
    install.counter.done.store(10, Ordering::Relaxed);
    install.counter.total.store(40, Ordering::Relaxed);
    assert_eq!(
        status_install(&engine).map(|info| info.phase),
        Some(InstallPhase::Downloading {
            done_bytes: 10,
            total_bytes: 40
        })
    );
    install.set_stage(Stage::Preparing);
    assert_eq!(
        status_install(&engine).map(|info| info.phase),
        Some(InstallPhase::Preparing)
    );
    install.finish(Ok(()));
    assert_eq!(status_install(&engine), None);
    let audit = engine
        .handle(Request::Audit {
            since: None,
            limit: None,
        })
        .expect("audit");
    let Reply::Audit { entries } = audit else {
        panic!("expected audit");
    };
    assert!(
        entries
            .iter()
            .any(|entry| entry.action == "create_linux" && entry.outcome == "made")
    );
}

#[test]
fn one_install_at_a_time_and_taken_names_are_refused() {
    let backend = FakeBackend::default().with_machine("dev", MachineState::Stopped);
    let engine = BrokerEngine::new(backend.clone());
    assert!(matches!(
        create(&engine, Some("dev")),
        Err(Error::AlreadyExists(_))
    ));
    create(&engine, Some("linux")).expect("first install");
    assert!(matches!(create(&engine, None), Err(Error::Busy(_))));

    // A failed install no longer blocks the next one.
    let install = backend.installs().pop().expect("install begun");
    install.finish(Err("disk full".into()));
    assert_eq!(
        status_install(&engine).map(|info| info.phase),
        Some(InstallPhase::Failed {
            message: "disk full".into()
        })
    );
    create(&engine, Some("linux")).expect("retry after failure");
}

#[test]
fn cancel_stops_a_running_install_then_dismisses_it() {
    let backend = FakeBackend::default();
    let engine = BrokerEngine::new(backend.clone());
    create(&engine, None).expect("create");
    let install = backend.installs().pop().expect("install begun");
    engine
        .handle(Request::CancelInstall { owner: human() })
        .expect("cancel");
    assert!(install.counter.cancel.load(Ordering::Relaxed));
    install.finish(Err("cancelled".into()));
    assert_eq!(
        status_install(&engine).map(|info| info.phase),
        Some(InstallPhase::Failed {
            message: "Stopped".into()
        })
    );
    let Reply::Install { install } = engine
        .handle(Request::CancelInstall { owner: human() })
        .expect("dismiss")
    else {
        panic!("expected install reply");
    };
    assert_eq!(install, None);
    assert_eq!(status_install(&engine), None);
}

#[test]
fn only_humans_create_or_stop_installs() {
    let engine = BrokerEngine::new(FakeBackend::default());
    let agent = Owner::new("codex", "Codex", OwnerKind::Agent).expect("owner");
    assert!(matches!(
        engine.handle(Request::CreateLinux {
            owner: agent.clone(),
            name: None,
            image: None,
        }),
        Err(Error::Unauthorized(_))
    ));
    assert!(matches!(
        engine.handle(Request::CancelInstall { owner: agent }),
        Err(Error::Unauthorized(_))
    ));
}

fn audit_outcomes(engine: &BrokerEngine<FakeBackend>, machine: &str) -> Vec<String> {
    let Ok(Reply::Audit { entries }) = engine.handle(Request::Audit {
        since: None,
        limit: None,
    }) else {
        panic!("expected audit");
    };
    entries
        .into_iter()
        .filter(|entry| entry.action == "create_linux" && entry.machine.as_deref() == Some(machine))
        .map(|entry| entry.outcome)
        .collect()
}

/// An install's end reaches the audit log even when nobody asked for status:
/// reading the log, dismissing a failure, or starting the next install
/// records it first, once.
#[test]
fn outcomes_are_audited_without_status_polling() {
    let backend = FakeBackend::default();
    let engine = BrokerEngine::new(backend.clone());
    let started = "started from ubuntu-wayland".to_owned();

    create(&engine, Some("first")).expect("first");
    backend.installs().pop().expect("install").finish(Ok(()));
    assert_eq!(
        audit_outcomes(&engine, "first"),
        [started.clone(), "made".into()]
    );

    create(&engine, Some("second")).expect("second");
    backend
        .installs()
        .pop()
        .expect("install")
        .finish(Err("disk full".into()));
    engine
        .handle(Request::CancelInstall { owner: human() })
        .expect("dismiss");
    assert_eq!(
        audit_outcomes(&engine, "second"),
        [started.clone(), "failed: disk full".into()]
    );

    create(&engine, Some("third")).expect("third");
    backend
        .installs()
        .pop()
        .expect("install")
        .finish(Err("no network".into()));
    create(&engine, Some("fourth")).expect("fourth replaces a failed install");
    assert_eq!(
        audit_outcomes(&engine, "third"),
        [started, "failed: no network".into()]
    );
}

#[test]
fn a_mac_shares_the_one_install_and_only_a_person_makes_it() {
    let backend = FakeBackend::default().with_machine("mac", MachineState::Stopped);
    let engine = BrokerEngine::new(backend.clone());
    let make = |owner: Owner| engine.handle(Request::CreateMacos { owner, name: None });
    let agent = Owner::new("a", "Agent", OwnerKind::Agent).expect("owner");
    assert!(matches!(make(agent), Err(Error::Unauthorized(_))));
    let Reply::Install {
        install: Some(started),
    } = make(human()).expect("create")
    else {
        panic!("expected install reply");
    };
    assert_eq!(started.machine, "mac-2");
    assert!(started.is_macos());
    assert!(matches!(create(&engine, None), Err(Error::Busy(_))));

    let install = backend.installs().pop().expect("install begun");
    install.set_percent(61);
    assert_eq!(
        status_install(&engine).and_then(|info| info.percent),
        Some(61)
    );
    install.finish(Ok(()));
    assert_eq!(status_install(&engine), None);
    let Reply::Audit { entries } = engine
        .handle(Request::Audit {
            since: None,
            limit: None,
        })
        .expect("audit")
    else {
        panic!("expected audit");
    };
    let macs = entries
        .iter()
        .filter(|entry| entry.action == "create_macos");
    assert_eq!(macs.count(), 2);
}

#[test]
fn macos_is_no_linux_image() {
    let engine = BrokerEngine::new(FakeBackend::default());
    assert!(matches!(
        engine.handle(Request::CreateLinux {
            owner: human(),
            name: None,
            image: Some("macos".into()),
        }),
        Err(Error::InvalidRequest(_))
    ));
}
