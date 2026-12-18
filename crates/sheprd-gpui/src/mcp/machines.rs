//! What one `sheprd mcp` process keeps about the virtual machines its client
//! works on: the scale of each machine's last screenshot, so clicks land
//! where the client saw them, and the machines it reserved, released when
//! the client disconnects.

use crate::cli::control::{ControlCommand, MachineCommand};
use sheprd_mcp::ToolResult;
use std::collections::{BTreeSet, HashMap};

/// A machine call, as what it changes here once it succeeds.
pub(super) enum Kind {
    Screenshot(String),
    Claim(String),
    Release(String),
    Other,
}

#[derive(Debug, Default)]
pub(super) struct Machines {
    /// Each machine's last screenshot's `click_scale`.
    scales: HashMap<String, f64>,
    /// The machines reserved and not released yet.
    claimed: BTreeSet<String>,
}

impl Machines {
    /// Maps a click from the client's last screenshot of its machine to
    /// the screen's pixels, and says what the call is.
    pub(super) fn prepare(&self, command: &mut ControlCommand) -> Kind {
        let ControlCommand::Machine(command) = command else {
            return Kind::Other;
        };
        match command {
            MachineCommand::Click { name, x, y, .. } => {
                if let Some(scale) = self.scales.get(name.as_str()) {
                    *x = scaled(*x, *scale);
                    *y = scaled(*y, *scale);
                }
                Kind::Other
            }
            MachineCommand::Screenshot { name, .. } => Kind::Screenshot(name.clone()),
            MachineCommand::Claim { name, .. } => Kind::Claim(name.clone()),
            MachineCommand::Release { name } => Kind::Release(name.clone()),
            _ => Kind::Other,
        }
    }

    /// Keeps what a successful call changed.
    pub(super) fn record(&mut self, kind: Kind, result: &ToolResult) {
        if result.is_error {
            return;
        }
        match kind {
            Kind::Screenshot(name) => {
                let scale = result
                    .structured_content
                    .as_ref()
                    .and_then(|data| data.get("click_scale"))
                    .and_then(serde_json::Value::as_f64)
                    .filter(|scale| scale.is_finite() && *scale > 0.0);
                if let Some(scale) = scale {
                    self.scales.insert(name, scale);
                }
            }
            Kind::Claim(name) => {
                self.claimed.insert(name);
            }
            Kind::Release(name) => {
                self.claimed.remove(&name);
            }
            Kind::Other => {}
        }
    }

    /// Whether this process holds any reservation.
    pub(super) fn has_claimed(&self) -> bool {
        !self.claimed.is_empty()
    }

    /// Whether this process currently holds `name`'s reservation.
    pub(super) fn is_claimed(&self, name: &str) -> bool {
        self.claimed.contains(name)
    }

    /// The machines still reserved, forgotten here.
    pub(super) fn take_claimed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.claimed).into_iter().collect()
    }
}

fn scaled(value: u32, scale: f64) -> u32 {
    (f64::from(value) * scale)
        .round()
        .clamp(0.0, f64::from(u32::MAX)) as u32
}
