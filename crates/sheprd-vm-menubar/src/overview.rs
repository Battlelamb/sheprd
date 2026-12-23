//! What the app's Overview shows, worked out from the broker's snapshot:
//! who is using each machine now, and who used them today.
//!
//! Plain data without any UI, so it is tested without a window.

pub mod timeline;

use crate::model::{BrokerSnapshot, MenuAction};
use sheprd_machine_broker_client::protocol::{
    GuestOs, MachineInfo, MachineState, Owner, OwnerKind,
};
use std::collections::BTreeSet;

/// What an owner without a project is filed under.
pub const NO_PROJECT: &str = "Project not shared";

/// Whose turn it is, which decides the color and the button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Driving {
    Nobody,
    You,
    Agent,
    /// An agent stopped and asked for a person.
    NeedsYou,
}

/// Someone at a machine, as the person recognizes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub kind: Driving,
    pub name: String,
    pub place: Option<Place>,
    /// Asset path of their logo.
    pub icon: &'static str,
}

/// Where an agent works.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub project: String,
    pub worktree: Option<String>,
}

impl Place {
    /// `project / worktree`, or the project alone.
    pub fn label(&self) -> String {
        match &self.worktree {
            Some(worktree) => format!("{} / {worktree}", self.project),
            None => self.project.clone(),
        }
    }
}

impl Who {
    pub fn new(owner: &Owner, needs_you: bool) -> Self {
        let (kind, name, icon) = match owner.kind {
            OwnerKind::Human => (Driving::You, "You".to_owned(), "icons/user.svg"),
            OwnerKind::Agent | OwnerKind::Automation => (
                if needs_you {
                    Driving::NeedsYou
                } else {
                    Driving::Agent
                },
                owner.label.clone(),
                agent_icon(&owner.label),
            ),
        };
        Self {
            kind,
            name,
            place: owner.context.as_ref().map(|context| Place {
                project: context.project.clone(),
                worktree: context.worktree.clone(),
            }),
            icon,
        }
    }

    /// Where they work, for agents: the person needs no project.
    pub fn place_label(&self) -> Option<String> {
        if self.kind == Driving::You {
            return None;
        }
        Some(
            self.place
                .as_ref()
                .map_or_else(|| NO_PROJECT.to_owned(), Place::label),
        )
    }

    /// `Claude Code in forecast / week-view`, for tooltips and screen readers.
    pub fn described(&self) -> String {
        match (&self.place, self.kind) {
            (Some(place), Driving::Agent | Driving::NeedsYou) => {
                format!("{} in {}", self.name, place.label())
            }
            _ => self.name.clone(),
        }
    }
}

/// The logo for an agent's reported name. Names are free text, so an unknown
/// one gets the generic mark.
fn agent_icon(label: &str) -> &'static str {
    let label = label.to_ascii_lowercase();
    [
        // keep-sorted start
        ("claude", "icons/agent-claude.svg"),
        ("codex", "icons/agent-codex.svg"),
        ("copilot", "icons/agent-copilot.svg"),
        ("cursor", "icons/agent-cursor.svg"),
        ("gemini", "icons/agent-gemini.svg"),
        ("opencode", "icons/agent-opencode.svg"),
        // keep-sorted end
    ]
    .into_iter()
    .find_map(|(name, icon)| label.contains(name).then_some(icon))
    .unwrap_or("icons/agent-generic.svg")
}

/// What pressing a machine's main button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    /// Start a stopped machine.
    Start,
    /// Resume a suspended one.
    Resume,
    TakeOver,
    /// Return it to the agent that waits.
    HandBack,
    StopDriving,
}

/// One machine, as the sidebar, its card, and its page show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineView {
    pub name: String,
    pub system: &'static str,
    pub state: MachineState,
    pub saved: bool,
    /// Whoever drives it now.
    pub who: Option<Who>,
    /// The agent waiting for the person to finish.
    pub waiting: Option<Who>,
    /// What the agent asked the person to do.
    pub need: Option<String>,
    /// Whether this app holds the person's lease, so its window can type.
    pub yours: bool,
    /// Deleted when its last user leaves.
    pub temporary: bool,
    pub source_image: Option<String>,
    pub disk_bytes: u64,
}

impl MachineView {
    pub fn new(machine: &MachineInfo, human_leases: &BTreeSet<String>) -> Self {
        let need = machine
            .driver
            .as_ref()
            .and_then(|lease| lease.paused_for_human.clone());
        Self {
            name: machine.name.clone(),
            system: system_name(machine.guest_os),
            state: machine.state.clone(),
            saved: machine.saved,
            who: machine
                .driver
                .as_ref()
                .map(|lease| Who::new(&lease.owner, need.is_some())),
            waiting: machine
                .parked
                .as_ref()
                .map(|lease| Who::new(&lease.owner, false)),
            need,
            yours: human_leases.contains(&machine.name),
            temporary: machine.disposable,
            source_image: machine.source_image.clone(),
            disk_bytes: machine.disk_bytes,
        }
    }

    pub fn driving(&self) -> Driving {
        self.who.as_ref().map_or(Driving::Nobody, |who| who.kind)
    }

    pub fn is_live(&self) -> bool {
        self.state.is_live()
    }

    pub fn is_running(&self) -> bool {
        self.state == MachineState::Running
    }

    pub fn state_label(&self) -> &'static str {
        match self.state {
            MachineState::Starting => "Starting…",
            MachineState::Running => "Running",
            MachineState::Saving => "Suspending…",
            MachineState::Failed { .. } => "Failed",
            MachineState::Stopped if self.saved => "Suspended",
            MachineState::Stopped => "Stopped",
        }
    }

    /// `You’re driving`, `Codex needs you`, `Claude Code`, or `Nobody driving`.
    pub fn who_label(&self) -> String {
        match &self.who {
            None if self.is_running() => "Nobody driving".to_owned(),
            None => self.state_label().to_owned(),
            Some(who) => match who.kind {
                Driving::You if self.yours => "You’re driving".to_owned(),
                // A person's lease this app does not hold: Sheprd, or a phone.
                Driving::You => "You’re driving elsewhere".to_owned(),
                Driving::NeedsYou => format!("{} needs you", who.name),
                Driving::Agent | Driving::Nobody => who.name.clone(),
            },
        }
    }

    /// The line under who is driving: what they need, or who waits.
    pub fn detail(&self) -> Option<String> {
        if let Some(need) = &self.need {
            return Some(need.clone());
        }
        if let Some(waiting) = &self.waiting {
            return Some(format!("{} is paused", waiting.described()));
        }
        match &self.state {
            MachineState::Failed { message } => Some(message.clone()),
            MachineState::Starting | MachineState::Saving => Some(self.state_label().to_owned()),
            MachineState::Stopped | MachineState::Running => None,
        }
    }

    /// The main button, or `None` while the machine changes state.
    pub fn primary(&self) -> Option<Primary> {
        match self.state {
            MachineState::Starting | MachineState::Saving => None,
            MachineState::Stopped if self.saved => Some(Primary::Resume),
            MachineState::Stopped | MachineState::Failed { .. } => Some(Primary::Start),
            MachineState::Running if self.yours && self.waiting.is_some() => {
                Some(Primary::HandBack)
            }
            MachineState::Running if self.yours => Some(Primary::StopDriving),
            MachineState::Running => Some(Primary::TakeOver),
        }
    }

    pub fn primary_label(&self, primary: Primary) -> String {
        match primary {
            Primary::Start => "Start".to_owned(),
            Primary::Resume => "Resume".to_owned(),
            Primary::TakeOver => "Take over".to_owned(),
            Primary::HandBack => self.waiting.as_ref().map_or_else(
                || "Hand back".to_owned(),
                |agent| format!("Hand back to {}", agent.name),
            ),
            Primary::StopDriving => "Stop driving".to_owned(),
        }
    }

    pub fn action(&self, primary: Primary) -> MenuAction {
        let name = self.name.clone();
        match primary {
            Primary::Start | Primary::Resume => MenuAction::StartVm(name),
            Primary::TakeOver => MenuAction::TakeOverVm(name),
            Primary::HandBack => MenuAction::HandBackVm(name),
            Primary::StopDriving => MenuAction::ReleaseHumanLease(name),
        }
    }
}

/// What a button says from the press until its action is done.
pub fn doing(action: &MenuAction) -> &'static str {
    match action {
        MenuAction::StartVm(_) => "Starting…",
        MenuAction::SuspendVm(_) => "Suspending…",
        MenuAction::StopVm { force: true, .. } => "Forcing off…",
        MenuAction::StopVm { .. } => "Shutting down…",
        MenuAction::TakeOverVm(_) => "Taking over…",
        MenuAction::HandBackVm(_) => "Handing back…",
        MenuAction::ReleaseHumanLease(_) => "Letting go…",
        MenuAction::EmergencyDisconnect => "Disconnecting…",
        MenuAction::CreateVm { .. } => "Making it…",
        MenuAction::DeleteVm(_) | MenuAction::DeleteImage(_) => "Deleting…",
        MenuAction::DuplicateVm { .. } => "Duplicating…",
        MenuAction::RenameVm { .. } | MenuAction::RenameImage { .. } => "Renaming…",
        MenuAction::SaveImage { .. } => "Saving…",
        MenuAction::ConnectAgent(_) => "Connecting…",
        MenuAction::RevokeKey(_) => "Revoking…",
        MenuAction::RestartBroker => "Restarting…",
        _ => "Working…",
    }
}

pub fn system_name(os: GuestOs) -> &'static str {
    match os {
        GuestOs::Custom => "Custom",
        GuestOs::Linux => "Linux",
        GuestOs::Macos => "macOS",
        GuestOs::Windows => "Windows",
    }
}

/// Every machine, in the broker’s order.
pub fn machines(snapshot: &BrokerSnapshot) -> Vec<MachineView> {
    snapshot
        .machines
        .iter()
        .map(|machine| MachineView::new(machine, &snapshot.human_leases))
        .collect()
}

/// One of this Mac's places for a running machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    Machine(Box<MachineView>),
    /// Taken by a VM of another program, such as Tart.
    Elsewhere,
    Free,
}

/// The slots, machines that need the person first.
pub fn slots(snapshot: &BrokerSnapshot) -> Vec<Slot> {
    let mut live: Vec<MachineView> = machines(snapshot)
        .into_iter()
        .filter(MachineView::is_live)
        .collect();
    live.sort_by_key(|machine| machine.driving() != Driving::NeedsYou);
    let mut slots: Vec<Slot> = live
        .into_iter()
        .map(|machine| Slot::Machine(Box::new(machine)))
        .collect();
    if let Some(capacity) = &snapshot.capacity {
        slots.extend((0..capacity.other_vms).map(|_| Slot::Elsewhere));
        slots.extend((0..capacity.available).map(|_| Slot::Free));
    }
    slots
}

/// `1 of 2 slots in use`.
pub fn slots_label(snapshot: &BrokerSnapshot) -> String {
    snapshot.capacity.as_ref().map_or_else(
        || "Not connected".to_owned(),
        |capacity| {
            format!(
                "{} of {} slots in use",
                capacity.in_use.saturating_add(capacity.other_vms),
                capacity.limit
            )
        },
    )
}

#[cfg(test)]
mod tests;
