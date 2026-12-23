#![allow(clippy::expect_used, clippy::panic)]

use super::suite::FakeBackend;
use crate::{BrokerEngine, Error, Result, engine::state::WaitTarget};
use sheprd_machine_broker_client::protocol::{
    BrokerSettings, ClaimTarget, LeaseId, LeaseInfo, LeasePolicy, MachineState, OnQuit, Owner,
    OwnerKind, Reply, Request, SettingsChange,
};
use sheprd_machine_protocol::Request as AgentRequest;
use tempfile::TempDir;

fn person() -> Owner {
    Owner::new("menubar", "Menu bar", OwnerKind::Human).expect("owner")
}

fn agent() -> Owner {
    Owner::new("codex", "Codex", OwnerKind::Agent).expect("owner")
}

fn engine() -> BrokerEngine<FakeBackend> {
    BrokerEngine::new(
        FakeBackend::default()
            .with_machine("one", MachineState::Stopped)
            .with_machine("two", MachineState::Stopped)
            .with_machine("live", MachineState::Stopped)
            .with_image("base"),
    )
}

fn change(engine: &BrokerEngine<FakeBackend>, change: SettingsChange) -> BrokerSettings {
    let owner = person();
    match engine
        .handle(Request::UpdateSettings { owner, change })
        .expect("update")
    {
        Reply::BrokerSettings { settings, problem } => {
            assert_eq!(problem, None);
            settings
        }
        other => panic!("expected settings, got {other:?}"),
    }
}

fn settings(engine: &BrokerEngine<FakeBackend>) -> (BrokerSettings, Option<String>) {
    match engine.handle(Request::Settings).expect("settings") {
        Reply::BrokerSettings { settings, problem } => (settings, problem),
        other => panic!("expected settings, got {other:?}"),
    }
}

fn claim(
    engine: &BrokerEngine<FakeBackend>,
    owner: Owner,
    target: ClaimTarget,
) -> Result<LeaseInfo> {
    match engine.handle(Request::Claim {
        target,
        owner,
        policy: LeasePolicy::disposable(600),
    })? {
        Reply::Claimed { lease } => Ok(lease),
        other => panic!("expected claimed, got {other:?}"),
    }
}

fn machine(name: &str) -> ClaimTarget {
    ClaimTarget::Machine { name: name.into() }
}

fn image() -> ClaimTarget {
    ClaimTarget::Image {
        image: "base".into(),
        name_prefix: None,
    }
}

fn drive(engine: &BrokerEngine<FakeBackend>, owner: Owner, name: &str) -> LeaseId {
    claim(engine, owner, machine(name)).expect("claim").lease_id
}

fn start(engine: &BrokerEngine<FakeBackend>, lease_id: &LeaseId) -> Result<Reply> {
    engine.handle(Request::Start {
        lease_id: lease_id.clone(),
    })
}

fn refused<T: std::fmt::Debug>(result: Result<T>) {
    assert!(matches!(result, Err(Error::Unauthorized(_))), "{result:?}");
}

#[test]
fn only_a_person_changes_the_settings() {
    let engine = engine();
    refused(engine.handle(Request::UpdateSettings {
        owner: agent(),
        change: SettingsChange::Power { allowed: true },
    }));
    assert_eq!(settings(&engine), (BrokerSettings::default(), None));
}

#[test]
fn agents_make_no_machines_or_images_when_told_not_to() {
    let engine = engine();
    change(&engine, SettingsChange::MakeMachines { allowed: false });
    refused(claim(&engine, agent(), image()));
    let lease_id = drive(&engine, agent(), "one");
    refused(engine.handle(Request::Snapshot {
        lease_id: lease_id.clone(),
        image: "mine".into(),
    }));
    refused(engine.handle(Request::Fork {
        lease_id,
        name: "copy".into(),
        owner: person(),
        ttl_seconds: None,
    }));
    claim(&engine, person(), image()).expect("a person still may");
}

/// The person changes the rules while agents wait their turn.
#[test]
fn a_waiting_agent_gets_the_rules_as_they_are_now() {
    let engine = BrokerEngine::new(
        FakeBackend::default()
            .with_machine("one", MachineState::Stopped)
            .with_image("base")
            .with_limit(2, 2),
    );
    let held = drive(&engine, person(), "one");
    let wait = |target| {
        engine.handle(Request::Claim {
            target,
            owner: agent(),
            policy: LeasePolicy {
                wait_seconds: 30,
                ttl_seconds: 600,
                ..LeasePolicy::default()
            },
        })
    };
    std::thread::scope(|scope| {
        let clone = scope.spawn(|| wait(image()));
        let named = scope.spawn(|| wait(machine("one")));
        for target in [WaitTarget::Capacity, WaitTarget::Machine("one".into())] {
            let waits = || {
                engine
                    .lock_state()
                    .has_waiter_with_at_least_priority(OwnerKind::Agent.priority(), &target)
            };
            while !waits() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        change(&engine, SettingsChange::MakeMachines { allowed: false });
        change(&engine, SettingsChange::LongestLease { seconds: 60 });
        refused(clone.join().expect("join"));

        engine
            .handle(Request::Release { lease_id: held })
            .expect("release");
        match named.join().expect("join").expect("claimed") {
            Reply::Claimed { lease } => assert!(lease.expires_in_seconds <= 60),
            other => panic!("expected claimed, got {other:?}"),
        }
    });
}

#[test]
fn agents_leave_the_power_alone_except_on_their_own_temporary_machines() {
    let engine = engine();
    change(&engine, SettingsChange::Power { allowed: false });
    let lease_id = drive(&engine, agent(), "one");
    refused(start(&engine, &lease_id));
    refused(engine.handle(Request::Stop {
        lease_id: lease_id.clone(),
        force: true,
    }));
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    refused(engine.handle(Request::Configure {
        lease_id,
        cpus: Some(8),
        memory_gib: None,
        display: None,
    }));
    let own = claim(&engine, agent(), image()).expect("clone");
    start(&engine, &own.lease_id).expect("its own temporary machine");
}

#[test]
fn agents_without_commands_keep_the_screen_and_the_mouse() {
    let engine = engine();
    let lease_id = drive(&engine, agent(), "one");
    start(&engine, &lease_id).expect("start");
    change(&engine, SettingsChange::RunCommands { allowed: false });
    let ask = |request| {
        engine.handle(Request::Agent {
            lease_id: lease_id.clone(),
            request,
        })
    };
    refused(ask(AgentRequest::Exec {
        argv: vec!["true".into()],
        cwd: None,
        timeout_ms: 1000,
    }));
    ask(AgentRequest::Screenshot).expect("screenshot");
    ask(AgentRequest::Move { x: 1, y: 1 }).expect("move");
}

#[test]
fn a_shorter_limit_reaches_leases_agents_already_have() {
    let engine = engine();
    let theirs = drive(&engine, agent(), "one");
    drive(&engine, person(), "two");
    let bounded = change(&engine, SettingsChange::LongestLease { seconds: 1 });
    assert_eq!(bounded.agents.longest_lease_seconds, 60);

    let Reply::Machines { machines } = engine.handle(Request::ListMachines).expect("list") else {
        panic!("expected machines");
    };
    let left = |name: &str| {
        machines
            .iter()
            .find(|item| item.name == name)
            .and_then(|item| item.driver.as_ref())
            .map(|lease| lease.expires_in_seconds)
            .expect("driver")
    };
    assert!(left("one") <= 60);
    assert!(left("two") > 60);
    let Reply::Renewed { lease } = engine
        .handle(Request::Renew {
            lease_id: theirs,
            ttl_seconds: Some(3600),
        })
        .expect("renew")
    else {
        panic!("expected renewed");
    };
    assert!(lease.expires_in_seconds <= 60);
}

#[test]
fn one_slot_stays_free_of_machines_agents_started() {
    let engine = engine();
    change(&engine, SettingsChange::KeepSlot { kept: true });
    let first = drive(&engine, agent(), "one");
    start(&engine, &first).expect("the first slot");
    // Letting go leaves the machine running, and still the agents' one.
    engine
        .handle(Request::Release { lease_id: first })
        .expect("release");
    let second = drive(&engine, agent(), "two");
    assert!(matches!(
        start(&engine, &second),
        Err(Error::CapacityFull(_))
    ));
    assert!(matches!(
        claim(&engine, agent(), image()),
        Err(Error::CapacityFull(_))
    ));
    let mine = drive(&engine, person(), "live");
    start(&engine, &mine).expect("the person's slot");
}

#[test]
fn settings_outlive_the_broker() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("settings.json");
    let first = engine();
    first.keep_settings(path.clone()).expect("a new file");
    change(&first, SettingsChange::Power { allowed: false });
    let saved = change(
        &first,
        SettingsChange::OnQuit {
            value: OnQuit::Suspend,
        },
    );
    assert!(!saved.agents.power);

    let second = engine();
    second.keep_settings(path).expect("read");
    assert_eq!(settings(&second), (saved, None));
}

#[test]
fn settings_that_cannot_be_read_give_agents_nothing() {
    let dir = TempDir::new().expect("dir");
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{ oops").expect("write");
    let engine = engine();
    engine.keep_settings(path).expect_err("unreadable");
    let (strict, problem) = settings(&engine);
    assert!(!strict.agents.run_commands && !strict.agents.power);
    assert!(problem.is_some());
    refused(claim(&engine, agent(), image()));

    // Setting one again writes a good file.
    change(&engine, SettingsChange::MakeMachines { allowed: true });
    claim(&engine, agent(), image()).expect("allowed again");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn defaults_for_new_machines_reach_their_installer() {
    use sheprd_machine_broker_client::protocol::NewMachineDefaults;
    let backend = FakeBackend::default();
    let engine = BrokerEngine::new(backend.clone());
    let defaults = NewMachineDefaults {
        cpus: Some(6),
        memory_gib: Some(12),
        display: Some("nonsense".into()),
    };
    engine
        .handle(Request::UpdateSettings {
            owner: person(),
            change: SettingsChange::NewMachines {
                defaults: defaults.clone(),
            },
        })
        .expect_err("not a display");
    let defaults = NewMachineDefaults {
        display: Some("1920x1200".into()),
        ..defaults
    };
    change(
        &engine,
        SettingsChange::NewMachines {
            defaults: defaults.clone(),
        },
    );
    engine
        .handle(Request::CreateLinux {
            owner: person(),
            name: None,
            image: None,
        })
        .expect("install");
    assert_eq!(backend.installs()[0].defaults(), &defaults);
}
