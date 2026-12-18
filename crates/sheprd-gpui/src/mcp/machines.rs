//! What one `sheprd mcp` process keeps about the virtual machines its client
//! works on: the scale of each machine's last screenshot, so pointer actions
//! land where the client saw them, and the machines it reserved, released when
//! the client disconnects.

use crate::cli::control::{ControlCommand, MachineCommand};
use sheprd_mcp::ToolResult;
use std::collections::{BTreeSet, HashMap};

/// Identifies a virtual machine on this computer (`host: None`) or borrowed
/// from another connected host (`host: Some(..)`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct Target {
    pub(super) host: Option<String>,
    pub(super) name: String,
}

impl Target {
    pub(super) fn new(host: Option<String>, name: String) -> Self {
        Self { host, name }
    }
}

/// A machine call, as what it changes here once it succeeds.
pub(super) enum Kind {
    Screenshot(Target),
    Claim(Target),
    Release(Target),
    Other,
}

#[derive(Debug, Default)]
pub(super) struct Machines {
    /// Each machine's last screenshot's `click_scale`.
    scales: HashMap<Target, f64>,
    /// The machines reserved and not released yet.
    claimed: BTreeSet<Target>,
}

impl Machines {
    /// Maps pointer coordinates from the client's last screenshot of its
    /// machine to the screen's pixels, and says what the call is.
    pub(super) fn prepare(&self, command: &mut ControlCommand) -> Kind {
        let ControlCommand::Machine(machine) = command else {
            return Kind::Other;
        };
        let (host, inner) = match machine {
            MachineCommand::On { host, command } => (Some(host.clone()), command.as_mut()),
            other => (None, other),
        };
        match inner {
            MachineCommand::Click { name, x, y, .. }
            | MachineCommand::Scroll { name, x, y, .. }
            | MachineCommand::Move { name, x, y } => {
                let target = Target::new(host, name.clone());
                if let Some(scale) = self.scales.get(&target) {
                    *x = scaled(*x, *scale);
                    *y = scaled(*y, *scale);
                }
                Kind::Other
            }
            MachineCommand::Drag {
                name,
                from_x,
                from_y,
                to_x,
                to_y,
                ..
            } => {
                let target = Target::new(host, name.clone());
                if let Some(scale) = self.scales.get(&target) {
                    *from_x = scaled(*from_x, *scale);
                    *from_y = scaled(*from_y, *scale);
                    *to_x = scaled(*to_x, *scale);
                    *to_y = scaled(*to_y, *scale);
                }
                Kind::Other
            }
            MachineCommand::Screenshot { name, .. } => {
                Kind::Screenshot(Target::new(host, name.clone()))
            }
            MachineCommand::Claim { name, .. } => Kind::Claim(Target::new(host, name.clone())),
            MachineCommand::Release { name } => Kind::Release(Target::new(host, name.clone())),
            _ => Kind::Other,
        }
    }

    /// Keeps what a successful call changed.
    pub(super) fn record(&mut self, kind: Kind, result: &ToolResult) {
        if result.is_error {
            return;
        }
        match kind {
            Kind::Screenshot(target) => {
                let scale = result
                    .structured_content
                    .as_ref()
                    .and_then(|data| data.get("click_scale"))
                    .and_then(serde_json::Value::as_f64)
                    .filter(|scale| scale.is_finite() && *scale > 0.0);
                if let Some(scale) = scale {
                    self.scales.insert(target, scale);
                }
            }
            Kind::Claim(target) => {
                self.claimed.insert(target);
            }
            Kind::Release(target) => {
                self.claimed.remove(&target);
            }
            Kind::Other => {}
        }
    }

    /// Whether this process holds any reservation.
    pub(super) fn has_claimed(&self) -> bool {
        !self.claimed.is_empty()
    }

    /// Whether this process currently holds `(host, name)`'s reservation.
    pub(super) fn is_claimed(&self, host: Option<&str>, name: &str) -> bool {
        self.claimed
            .contains(&Target::new(host.map(str::to_owned), name.to_owned()))
    }

    /// The machines still reserved, forgotten here.
    pub(super) fn take_claimed(&mut self) -> Vec<Target> {
        std::mem::take(&mut self.claimed).into_iter().collect()
    }
}

fn scaled(value: u32, scale: f64) -> u32 {
    (f64::from(value) * scale)
        .round()
        .clamp(0.0, f64::from(u32::MAX)) as u32
}
