//! What the person decides for every client of the broker. The broker keeps it
//! and applies the agents' rules itself, so no client can pass them by.

use super::{MAX_LEASE_TTL_SECONDS, clamp_ttl};
use serde::{Deserialize, Serialize};

/// Shortest limit the person can set on an agent's lease. A client renews
/// often enough for a minute.
pub const MIN_AGENT_LEASE_SECONDS: u64 = 60;

/// What happens to running machines when the person quits the app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnQuit {
    #[default]
    LeaveRunning,
    Suspend,
    Ask,
}

/// What agents and automations may do with machines, besides seeing the screen
/// and using the mouse and keyboard of one they drive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentRules {
    /// Make machines from images, copy machines, and save images.
    pub make_machines: bool,
    /// Start, suspend, and stop machines, and change their processors and
    /// memory. They always may with a temporary machine of their own.
    pub power: bool,
    /// Run commands through the guest agent, which file copies and the
    /// clipboard also use.
    pub run_commands: bool,
    /// Longest an agent keeps a machine without a sign of life.
    pub longest_lease_seconds: u64,
    /// Keep one slot free of machines agents started, where there are several.
    pub keep_slot_for_person: bool,
}

impl Default for AgentRules {
    fn default() -> Self {
        Self {
            make_machines: true,
            power: true,
            run_commands: true,
            longest_lease_seconds: MAX_LEASE_TTL_SECONDS,
            keep_slot_for_person: false,
        }
    }
}

impl AgentRules {
    /// Rules that allow nothing, for when the person's own cannot be read.
    pub fn strictest() -> Self {
        Self {
            make_machines: false,
            power: false,
            run_commands: false,
            longest_lease_seconds: MIN_AGENT_LEASE_SECONDS,
            keep_slot_for_person: true,
        }
    }
}

/// What a machine installed from scratch starts with. `None` leaves it to the
/// installer. A machine made from an image keeps what the image has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewMachineDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_gib: Option<u16>,
    /// `fit`, or a size such as `1920x1200`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrokerSettings {
    pub on_quit: OnQuit,
    pub agents: AgentRules,
    pub new_machines: NewMachineDefaults,
}

impl BrokerSettings {
    /// These settings with `change` made, its numbers brought within bounds.
    #[must_use]
    pub fn changed(mut self, change: SettingsChange) -> Self {
        match change {
            SettingsChange::OnQuit { value } => self.on_quit = value,
            SettingsChange::MakeMachines { allowed } => self.agents.make_machines = allowed,
            SettingsChange::Power { allowed } => self.agents.power = allowed,
            SettingsChange::RunCommands { allowed } => self.agents.run_commands = allowed,
            SettingsChange::KeepSlot { kept } => self.agents.keep_slot_for_person = kept,
            SettingsChange::LongestLease { seconds } => {
                self.agents.longest_lease_seconds = seconds;
            }
            SettingsChange::NewMachines { defaults } => self.new_machines = defaults,
        }
        self.within_bounds()
    }

    /// Brings numbers edited by hand within bounds.
    #[must_use]
    pub fn within_bounds(mut self) -> Self {
        let longest = &mut self.agents.longest_lease_seconds;
        *longest = clamp_ttl(*longest).max(MIN_AGENT_LEASE_SECONDS);
        self
    }
}

/// One change to [`BrokerSettings`], so that two clients changing different
/// things do not undo each other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "setting", rename_all = "snake_case")]
pub enum SettingsChange {
    // keep-sorted start
    KeepSlot { kept: bool },
    LongestLease { seconds: u64 },
    MakeMachines { allowed: bool },
    NewMachines { defaults: NewMachineDefaults },
    OnQuit { value: OnQuit },
    Power { allowed: bool },
    RunCommands { allowed: bool },
    // keep-sorted end
}
