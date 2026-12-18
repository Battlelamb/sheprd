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
    /// Known host IDs and lowercased labels mapped to their canonical host ID,
    /// matching `control::server::hosts::named`.
    host_ids: HashMap<String, String>,
    /// Lowercased host labels mapped to their canonical host ID.
    host_labels: HashMap<String, String>,
}

impl Machines {
    /// Updates the known host ID / label table from a `host list` JSON array.
    pub(super) fn update_hosts(&mut self, data: &serde_json::Value) {
        let Some(entries) = data.as_array() else {
            return;
        };
        let mut ids = HashMap::new();
        let mut labels = HashMap::new();
        for entry in entries {
            let Some(id) = entry.get("id").and_then(serde_json::Value::as_str) else {
                continue;
            };
            ids.insert(id.to_owned(), id.to_owned());
            if let Some(label) = entry.get("label").and_then(serde_json::Value::as_str) {
                labels
                    .entry(label.to_ascii_lowercase())
                    .or_insert_with(|| id.to_owned());
            }
        }
        if !ids.is_empty() {
            self.host_ids = ids;
            self.host_labels = labels;
        }
    }

    /// Resolves `host` (an ID or case-insensitive label) to its canonical host
    /// ID when known, matching `control::server::hosts::named`.
    pub(super) fn resolve_host(&self, host: &str) -> Option<String> {
        self.host_ids
            .get(host)
            .or_else(|| self.host_labels.get(&host.to_ascii_lowercase()))
            .cloned()
    }

    /// Stable map key for `host`: canonical host ID when known, else ASCII
    /// lowercased so label-case variations still share scales and claims.
    fn host_key(&self, host: Option<&str>) -> Option<String> {
        host.map(|host| {
            self.resolve_host(host)
                .unwrap_or_else(|| host.to_ascii_lowercase())
        })
    }

    /// Maps pointer coordinates from the client's last screenshot of its
    /// machine to the screen's pixels, and says what the call is.
    pub(super) fn prepare(&self, command: &mut ControlCommand) -> Kind {
        let ControlCommand::Machine(machine) = command else {
            return Kind::Other;
        };
        let (host, inner) = match machine {
            MachineCommand::On { host, command } => {
                if let Some(canonical) = self.resolve_host(host) {
                    *host = canonical;
                }
                (self.host_key(Some(host.as_str())), command.as_mut())
            }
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
            .contains(&Target::new(self.host_key(host), name.to_owned()))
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
