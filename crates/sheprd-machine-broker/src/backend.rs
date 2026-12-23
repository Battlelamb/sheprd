//! Host virtual machine backend abstraction and native implementation.

mod host;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

pub use host::HostBackend;
#[cfg(target_os = "macos")]
pub use macos::vm_service;

use crate::{Result, install::Install};
use sheprd_machine_broker_client::protocol::{
    CapacityInfo, GuestOs, ImageInfo, MachineState, NetworkPolicy,
};
use sheprd_machine_host::Name;
use sheprd_machine_protocol::Request as AgentRequest;
use std::sync::Arc;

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
    fn rename_machine(&self, name: &Name, new_name: &Name) -> Result<()> {
        let _ = (name, new_name);
        Err(crate::Error::Unsupported(
            "machines cannot be renamed".into(),
        ))
    }
    fn delete_image(&self, image: &Name) -> Result<()> {
        let _ = image;
        Err(crate::Error::Unsupported("images cannot be deleted".into()))
    }
    fn rename_image(&self, image: &Name, new_name: &Name) -> Result<()> {
        let _ = (image, new_name);
        Err(crate::Error::Unsupported("images cannot be renamed".into()))
    }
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
    /// Starts making Linux machine `install` on a worker of its own and
    /// returns at once; the worker reports through `install` as it goes.
    fn begin_linux_install(&self, install: Arc<Install>) -> Result<()> {
        let _ = install;
        Err(crate::Error::Unsupported(
            "this backend cannot make Linux machines".into(),
        ))
    }
    /// Starts putting Apple's newest macOS on machine `install`, as
    /// [`Self::begin_linux_install`] does.
    fn begin_macos_install(&self, install: Arc<Install>) -> Result<()> {
        let _ = install;
        Err(crate::Error::Unsupported(
            "macOS machines can only be made on a Mac with Apple silicon".into(),
        ))
    }
}
