#![allow(clippy::expect_used, clippy::panic)]

use super::suite::FakeBackend;
use crate::{BrokerEngine, Error};
use sheprd_machine_broker_client::protocol::{
    ClaimTarget, LeaseId, LeasePolicy, MachineInfo, MachineState, Owner, OwnerKind, Reply, Request,
};

fn person() -> Owner {
    Owner::new("menubar", "Menu bar", OwnerKind::Human).expect("owner")
}

fn agent() -> Owner {
    Owner::new("codex", "Codex", OwnerKind::Agent).expect("owner")
}

fn engine() -> BrokerEngine<FakeBackend> {
    BrokerEngine::new(
        FakeBackend::default()
            .with_machine("dev", MachineState::Stopped)
            .with_machine("live", MachineState::Running)
            .with_image("base"),
    )
}

fn delete(engine: &BrokerEngine<FakeBackend>, machine: &str) -> crate::Result<Reply> {
    engine.handle(Request::DeleteMachine {
        owner: person(),
        machine: machine.into(),
    })
}

fn rename(engine: &BrokerEngine<FakeBackend>, machine: &str, name: &str) -> crate::Result<Reply> {
    engine.handle(Request::RenameMachine {
        owner: person(),
        machine: machine.into(),
        name: name.into(),
    })
}

fn claim(engine: &BrokerEngine<FakeBackend>, target: ClaimTarget) -> (String, LeaseId) {
    let claimed = engine
        .handle(Request::Claim {
            target,
            owner: agent(),
            policy: LeasePolicy::disposable(60),
        })
        .expect("claim");
    let Reply::Claimed { lease } = claimed else {
        panic!("expected claimed, got {claimed:?}");
    };
    (lease.machine, lease.lease_id)
}

fn machines(engine: &BrokerEngine<FakeBackend>) -> Vec<MachineInfo> {
    match engine.handle(Request::ListMachines).expect("list") {
        Reply::Machines { machines } => machines,
        other => panic!("expected machines, got {other:?}"),
    }
}

fn names(engine: &BrokerEngine<FakeBackend>) -> Vec<String> {
    machines(engine).into_iter().map(|item| item.name).collect()
}

#[test]
fn only_a_person_manages_machines_and_images() {
    let engine = engine();
    let (owner, machine, image) = (agent(), "dev".to_owned(), "base".to_owned());
    let name = "other".to_owned();
    for request in [
        Request::CreateMachine {
            owner: owner.clone(),
            image: image.clone(),
            name: name.clone(),
            disposable: false,
            ttl_seconds: None,
        },
        Request::DeleteMachine {
            owner: owner.clone(),
            machine: machine.clone(),
        },
        Request::RenameMachine {
            owner: owner.clone(),
            machine: machine.clone(),
            name: name.clone(),
        },
        Request::KeepMachine {
            owner: owner.clone(),
            machine,
        },
        Request::DeleteImage {
            owner: owner.clone(),
            image: image.clone(),
        },
        Request::RenameImage { owner, image, name },
    ] {
        assert!(matches!(
            engine.handle(request),
            Err(Error::Unauthorized(_))
        ));
    }
    assert_eq!(names(&engine), ["dev", "live"]);
}

#[test]
fn a_machine_in_use_or_running_is_neither_deleted_nor_renamed() {
    let engine = engine();
    assert!(matches!(
        delete(&engine, "live"),
        Err(Error::MachineRunning(_))
    ));
    assert!(matches!(
        rename(&engine, "live", "other"),
        Err(Error::MachineRunning(_))
    ));

    let (_, lease_id) = claim(&engine, ClaimTarget::Machine { name: "dev".into() });
    assert!(matches!(delete(&engine, "dev"), Err(Error::Busy(_))));
    assert!(matches!(
        rename(&engine, "dev", "other"),
        Err(Error::Busy(_))
    ));

    // A refusal leaves nothing reserved behind it.
    engine
        .handle(Request::Release { lease_id })
        .expect("release");
    assert!(matches!(
        rename(&engine, "dev", "live"),
        Err(Error::AlreadyExists(_))
    ));
    rename(&engine, "dev", "work").expect("rename");
    assert_eq!(names(&engine), ["live", "work"]);
    delete(&engine, "work").expect("delete");
    assert_eq!(names(&engine), ["live"]);
    assert!(matches!(delete(&engine, "work"), Err(Error::NotFound(_))));
}

#[test]
fn a_name_freed_by_a_rename_or_delete_can_be_claimed_again() {
    let engine = engine();
    rename(&engine, "dev", "work").expect("rename");
    rename(&engine, "work", "dev").expect("rename back");
    let (machine, _) = claim(&engine, ClaimTarget::Machine { name: "dev".into() });
    assert_eq!(machine, "dev");
}

#[test]
fn a_kept_machine_outlives_the_agent_that_goes_on_using_it() {
    let engine = engine();
    let (machine, lease_id) = claim(
        &engine,
        ClaimTarget::Image {
            image: "base".into(),
            name_prefix: None,
        },
    );
    let kept = engine
        .handle(Request::KeepMachine {
            owner: person(),
            machine: machine.clone(),
        })
        .expect("keep");
    let Reply::Machine { machine: info } = kept else {
        panic!("expected machine, got {kept:?}");
    };
    assert!(!info.disposable);
    assert!(info.driver.is_some_and(|lease| lease.owner == agent()));

    let released = engine
        .handle(Request::Release { lease_id })
        .expect("release");
    assert!(matches!(released, Reply::Released { deleted: false, .. }));
    assert!(names(&engine).contains(&machine));
}

#[test]
fn an_image_is_renamed_then_deleted() {
    let engine = engine();
    let renamed = engine
        .handle(Request::RenameImage {
            owner: person(),
            image: "base".into(),
            name: "clean".into(),
        })
        .expect("rename");
    assert!(matches!(renamed, Reply::Image { image } if image.name == "clean"));
    let delete = Request::DeleteImage {
        owner: person(),
        image: "clean".into(),
    };
    engine.handle(delete.clone()).expect("delete");
    assert!(matches!(engine.handle(delete), Err(Error::NotFound(_))));
}

#[test]
fn a_person_names_a_new_machine_even_with_every_slot_taken() {
    let engine = BrokerEngine::new(
        FakeBackend::default()
            .with_machine("live", MachineState::Running)
            .with_image("base")
            .with_limit(1, 0),
    );
    let create = |name: &str, disposable| {
        engine.handle(Request::CreateMachine {
            owner: person(),
            image: "base".into(),
            name: name.into(),
            disposable,
            ttl_seconds: None,
        })
    };
    assert!(matches!(
        create("live", false),
        Err(Error::AlreadyExists(_))
    ));
    let made = create("qa", true).expect("create");
    let Reply::Claimed { lease } = made else {
        panic!("expected claimed, got {made:?}");
    };
    assert_eq!(lease.machine, "qa");
    assert!(lease.disposable);
    assert_eq!(names(&engine), ["live", "qa"]);

    engine
        .handle(Request::Release {
            lease_id: lease.lease_id,
        })
        .expect("release");
    assert_eq!(names(&engine), ["live"]);
}
