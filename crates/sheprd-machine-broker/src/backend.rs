//! Host virtual machine backend abstraction and native implementation.

mod host;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

pub use host::HostBackend;

use crate::Result;
use sheprd_machine_broker_client::protocol::{
    CapacityInfo, GuestOs, ImageInfo, MachineState, NetworkPolicy,
};
use sheprd_machine_host::Name;
use sheprd_machine_protocol::Request as AgentRequest;

/// Machine metadata and live state reported by a [`Backend`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendMachine {
    pub name: String,
    pub guest_os: GuestOs,
    pub state: MachineState,
    pub saved: bool,
    pub ready: bool,
    pub disk_bytes: u64,
}

/// Hypervisor and on-disk storage interface behind [`crate::BrokerEngine`].
///
/// Production code uses [`HostBackend`]; tests inject an in-memory backend so
/// lease semantics, preemption, priority queues, and disposable cleanup are
/// verified without starting real virtual machines.
pub trait Backend: Send + Sync {
    /// Whether this backend actively enforces `policy`. Claims requesting an
    /// unsupported network restriction are refused instead of silently falling
    /// back to unrestricted host NAT.
    fn supports_network_policy(&self, policy: &NetworkPolicy) -> bool {
        matches!(policy, NetworkPolicy::HostNat)
    }

    fn list_machines(&self) -> Result<Vec<BackendMachine>>;
    fn list_images(&self) -> Result<Vec<ImageInfo>>;
    fn capacity(&self) -> Result<CapacityInfo>;
    fn create_from_image(&self, name: &Name, image: &Name) -> Result<()>;
    fn fork_machine(&self, source: &Name, name: &Name) -> Result<()>;
    fn delete_machine(&self, name: &Name) -> Result<()>;
    fn save_image(&self, machine: &Name, image: &Name) -> Result<ImageInfo>;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    /// An empty patch reads the persisted settings without writing them.
    fn configure(
        &self,
        _name: &Name,
        _patch: sheprd_machine_host::Patch,
    ) -> Result<sheprd_machine_host::Settings> {
        Err(crate::Error::Unsupported("VM settings unavailable".into()))
    }
    fn start(&self, name: &Name) -> Result<MachineState>;
    fn suspend(&self, name: &Name) -> Result<MachineState>;
    fn stop(&self, name: &Name, force: bool) -> Result<MachineState>;
    fn agent_request(&self, name: &Name, request: &AgentRequest) -> Result<serde_json::Value>;
}
