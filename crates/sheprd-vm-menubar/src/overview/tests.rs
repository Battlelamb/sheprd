#![allow(clippy::unwrap_used)]

use super::*;
use sheprd_machine_broker_client::protocol::{CapacityInfo, LeaseRole, LeaseSummary, OwnerContext};

fn agent(label: &str, place: Option<(&str, &str)>) -> Owner {
    let owner = Owner::new(label, label, OwnerKind::Agent).unwrap();
    match place {
        Some((project, worktree)) => Owner {
            context: Some(Box::new(
                OwnerContext::new(project, Some(worktree.to_owned())).unwrap(),
            )),
            ..owner
        },
        None => owner,
    }
}

fn lease(owner: Owner, paused: Option<&str>) -> LeaseSummary {
    LeaseSummary {
        owner,
        role: LeaseRole::Driver,
        disposable: false,
        source_image: None,
        expires_in_seconds: 60,
        paused_for_human: paused.map(str::to_owned),
    }
}

fn machine(name: &str, state: MachineState, driver: Option<LeaseSummary>) -> MachineInfo {
    MachineInfo {
        name: name.into(),
        guest_os: GuestOs::Macos,
        state,
        saved: false,
        ready: true,
        disk_bytes: 1,
        driver,
        watchers: 0,
        disposable: false,
        source_image: None,
        parked: None,
    }
}

fn view(machine: &MachineInfo, yours: bool) -> MachineView {
    let leases = yours.then(|| machine.name.clone()).into_iter().collect();
    MachineView::new(machine, &leases)
}

#[test]
fn an_agent_is_shown_with_its_project_and_worktree() {
    let owner = agent("Claude Code", Some(("forecast", "week-view")));
    let shown = view(
        &machine("dev", MachineState::Running, Some(lease(owner, None))),
        false,
    );
    let who = shown.who.clone().unwrap();
    assert_eq!(who.icon, "icons/agent-claude.svg");
    assert_eq!(who.place_label().as_deref(), Some("forecast / week-view"));
    assert_eq!(shown.who_label(), "Claude Code");
    assert_eq!(shown.primary(), Some(Primary::TakeOver));
}

#[test]
fn an_agent_that_names_no_project_says_so() {
    let who = Who::new(&agent("Some Client", None), false);
    assert_eq!(who.place_label().as_deref(), Some(NO_PROJECT));
    assert_eq!(who.icon, "icons/agent-generic.svg");
}

#[test]
fn an_agent_asking_for_a_person_shows_what_it_needs() {
    let owner = agent("Codex", Some(("storefront", "pay")));
    let shown = view(
        &machine(
            "dev",
            MachineState::Running,
            Some(lease(owner, Some("Sign in"))),
        ),
        false,
    );
    assert_eq!(shown.driving(), Driving::NeedsYou);
    assert_eq!(shown.who_label(), "Codex needs you");
    assert_eq!(shown.detail().as_deref(), Some("Sign in"));
}

#[test]
fn driving_with_an_agent_waiting_offers_to_hand_back() {
    let you = Owner::new("vm-menubar", "macOS Menu Bar", OwnerKind::Human).unwrap();
    let mut held = machine("dev", MachineState::Running, Some(lease(you, None)));
    held.parked = Some(Box::new(lease(
        agent("Codex", Some(("storefront", "pay"))),
        None,
    )));
    let shown = view(&held, true);
    let primary = shown.primary().unwrap();
    assert_eq!(shown.primary_label(primary), "Hand back to Codex");
    assert_eq!(shown.action(primary), MenuAction::HandBackVm("dev".into()));
    assert_eq!(
        shown.detail().as_deref(),
        Some("Codex in storefront / pay is paused")
    );

    held.parked = None;
    assert_eq!(view(&held, true).primary(), Some(Primary::StopDriving));
    // The lease is Sheprd's or a phone's: only taking over is possible here.
    assert_eq!(view(&held, false).primary(), Some(Primary::TakeOver));
    assert_eq!(view(&held, false).who_label(), "You’re driving elsewhere");
}

#[test]
fn a_machine_changing_state_has_no_button() {
    for (state, primary) in [
        (MachineState::Starting, None),
        (MachineState::Saving, None),
        (MachineState::Stopped, Some(Primary::Start)),
    ] {
        assert_eq!(view(&machine("dev", state, None), false).primary(), primary);
    }
    let mut saved = machine("dev", MachineState::Stopped, None);
    saved.saved = true;
    assert_eq!(view(&saved, false).primary(), Some(Primary::Resume));
}

#[test]
fn slots_show_who_needs_you_first_and_count_other_programs() {
    let snapshot = BrokerSnapshot {
        machines: vec![
            machine("idle", MachineState::Running, None),
            machine("off", MachineState::Stopped, None),
            machine(
                "asks",
                MachineState::Running,
                Some(lease(agent("Codex", None), Some("Sign in"))),
            ),
        ],
        capacity: Some(CapacityInfo::new(2, 1, 4)),
        ..BrokerSnapshot::default()
    };
    let slots = slots(&snapshot);
    let names: Vec<&str> = slots
        .iter()
        .map(|slot| match slot {
            Slot::Machine(machine) => machine.name.as_str(),
            Slot::Elsewhere => "elsewhere",
            Slot::Free => "free",
        })
        .collect();
    assert_eq!(names, ["asks", "idle", "elsewhere", "free"]);
    assert_eq!(slots_label(&snapshot), "3 of 4 slots in use");
}
