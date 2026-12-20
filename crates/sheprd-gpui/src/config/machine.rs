//! `[machine]`: virtual Macs shared between the user's computers
//! (`docs/remote-machines-plan.md`).
use serde::Deserialize;

/// The longest host list `borrow_from` keeps.
const MAX_BORROW_FROM: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MachineConfig {
    /// Whether the user's other computers may borrow this computer's virtual
    /// machines over SSH. A Mac whose slots Tart or another program uses never
    /// lends, whatever this says.
    pub lend: bool,
    /// Hosts, by ID or label, the user chose to borrow from without being
    /// asked each time.
    pub borrow_from: Vec<String>,
    /// Optional explicit cap on simultaneous active VMs on Linux KVM hosts.
    /// `None` uses the host's RAM/CPU headroom instead of Apple's 2-VM cap.
    pub max_active: Option<u32>,
    /// Whether Sheprd launches the macOS VM menu bar helper (`SheprdVMMenuBar.app`)
    /// when enabled in Settings > Virtual Machines (never duplicating a running
    /// standalone copy).
    pub vm_menubar: bool,
    /// Whether the local `sheprd-machine-broker` background service is enabled
    /// for external MCP clients (Claude Desktop, Cursor, Moltis, etc.).
    pub mcp_broker: bool,
}

impl Default for MachineConfig {
    fn default() -> Self {
        Self {
            lend: true,
            borrow_from: Vec::new(),
            max_active: None,
            vm_menubar: false,
            mcp_broker: false,
        }
    }
}

impl MachineConfig {
    /// Whether the user chose to borrow from `host` without being asked.
    pub(crate) fn borrows_from(&self, host: &str) -> bool {
        self.borrow_from.iter().any(|known| known == host)
    }

    /// The list with `host` added, for saving; `None` when it is there
    /// already or the list is full.
    pub(crate) fn adding(&self, host: &str) -> Option<Vec<String>> {
        if self.borrows_from(host) || self.borrow_from.len() >= MAX_BORROW_FROM {
            return None;
        }
        let mut hosts = self.borrow_from.clone();
        hosts.push(host.to_owned());
        hosts.sort();
        Some(hosts)
    }
}

#[cfg(test)]
mod tests;
