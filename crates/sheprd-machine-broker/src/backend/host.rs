//! Production [`Backend`] wired to `sheprd-machine-host` and the platform VM
//! service (`sheprd-vm` on macOS, QEMU/KVM on Linux).

use super::{Backend, BackendMachine};
use crate::{Error, Result, install::Install};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use sheprd_machine_broker_client::protocol::GuestOs;
use sheprd_machine_broker_client::protocol::{CapacityInfo, ImageInfo, MachineState};
use sheprd_machine_host::Name;
use sheprd_machine_protocol::Request as AgentRequest;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use super::linux::LinuxRuntime as PlatformRuntime;
#[cfg(target_os = "macos")]
use super::macos::MacosRuntime as PlatformRuntime;

/// Real host backend backed by `sheprd-machine-host` on disk and the native
/// hypervisor runtime.
pub struct HostBackend {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    runtime: PlatformRuntime,
}

impl Default for HostBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl HostBackend {
    pub fn new() -> Self {
        Self {
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            runtime: PlatformRuntime::new(),
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn map_guest_os(os: sheprd_machine_host::metadata::GuestOs) -> GuestOs {
    use sheprd_machine_host::metadata::GuestOs as HostOs;
    match os {
        HostOs::Macos => GuestOs::Macos,
        HostOs::Linux => GuestOs::Linux,
        HostOs::Windows => GuestOs::Windows,
        HostOs::Custom => GuestOs::Custom,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Backend for HostBackend {
    fn list_machines(&self) -> Result<Vec<BackendMachine>> {
        let listings = sheprd_machine_host::store::list()?;
        let live = self.runtime.states();
        Ok(listings
            .into_iter()
            .map(|item| {
                let name = item.name.as_str().to_owned();
                let state = live.get(&name).cloned().unwrap_or(MachineState::Stopped);
                BackendMachine {
                    name,
                    guest_os: map_guest_os(item.guest.os),
                    state,
                    saved: item.saved,
                    ready: item.ready,
                    disk_bytes: item.disk_bytes,
                }
            })
            .collect())
    }

    fn list_images(&self) -> Result<Vec<ImageInfo>> {
        let images = sheprd_machine_host::image::list()?;
        Ok(images
            .into_iter()
            .map(|image| ImageInfo {
                name: image.name.as_str().to_owned(),
                guest_os: map_guest_os(image.guest.os),
                disk_bytes: image.disk_bytes,
            })
            .collect())
    }

    fn capacity(&self) -> Result<CapacityInfo> {
        Ok(host_capacity(&self.runtime))
    }

    fn create_from_image(&self, name: &Name, image: &Name) -> Result<()> {
        sheprd_machine_host::image::create(name, image)?;
        Ok(())
    }

    fn fork_machine(&self, source: &Name, name: &Name) -> Result<()> {
        sheprd_machine_host::image::fork(source, name)?;
        Ok(())
    }

    fn delete_machine(&self, name: &Name) -> Result<()> {
        sheprd_machine_host::store::delete(name)?;
        Ok(())
    }

    fn rename_machine(&self, name: &Name, new_name: &Name) -> Result<()> {
        Ok(sheprd_machine_host::store::rename(name, new_name)?)
    }

    fn delete_image(&self, image: &Name) -> Result<()> {
        Ok(sheprd_machine_host::image::delete(image)?)
    }

    fn rename_image(&self, image: &Name, new_name: &Name) -> Result<()> {
        Ok(sheprd_machine_host::image::rename(image, new_name)?)
    }

    fn save_image(&self, machine: &Name, image: &Name) -> Result<ImageInfo> {
        sheprd_machine_host::image::save(machine, image)?;
        let saved = sheprd_machine_host::image::list()?
            .into_iter()
            .find(|item| item.name == *image)
            .ok_or_else(|| Error::NotFound(format!("image {}", image.as_str())))?;
        Ok(ImageInfo {
            name: saved.name.as_str().to_owned(),
            guest_os: map_guest_os(saved.guest.os),
            disk_bytes: saved.disk_bytes,
        })
    }

    fn configure(
        &self,
        name: &Name,
        patch: sheprd_machine_host::Patch,
    ) -> Result<sheprd_machine_host::Settings> {
        use sheprd_machine_host::{Limits, Patch, store};
        if patch == Patch::default() {
            return store::list()?
                .into_iter()
                .find(|item| &item.name == name)
                .map(|item| item.settings)
                .ok_or_else(|| Error::NotFound(name.as_str().into()));
        }
        Ok(store::update_settings_with_guest(name, |os, current| {
            let settings = patch.apply(current);
            Limits::host_for_guest(os).check(&settings)?;
            Ok(settings)
        })?)
    }

    fn start(&self, name: &Name) -> Result<MachineState> {
        self.runtime.start(name)
    }

    fn suspend(&self, name: &Name) -> Result<MachineState> {
        self.runtime.suspend(name)
    }

    fn stop(&self, name: &Name, force: bool) -> Result<MachineState> {
        self.runtime.stop(name, force)
    }

    fn agent_request(&self, name: &Name, request: &AgentRequest) -> Result<serde_json::Value> {
        self.runtime.agent_request(name, request)
    }

    fn begin_linux_install(&self, install: Arc<Install>) -> Result<()> {
        std::thread::Builder::new()
            .name("broker-linux-install".into())
            .spawn(move || {
                let made = sheprd_machine_host::install::linux::provision(
                    install.machine(),
                    install.image(),
                    &install.counter,
                    |stage| install.set_stage(stage),
                );
                if let Err(error) = &made {
                    tracing::warn!(machine = %install.machine(), %error, "Cannot make a Linux machine");
                }
                if made.is_ok()
                    && let Err(error) = apply_defaults(&install, (0, 0))
                {
                    // The machine is fine as the installer left it.
                    tracing::warn!(machine = %install.machine(), %error, "Cannot apply the defaults for new machines");
                }
                install.finish(made.map(|_| ()).map_err(|error| error.to_string()));
            })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn begin_macos_install(&self, install: Arc<Install>) -> Result<()> {
        let runtime = self.runtime.clone();
        std::thread::Builder::new()
            .name("broker-macos-install".into())
            .spawn(move || {
                // Another machine may take the last slot during the download.
                let free = || host_capacity(&runtime).available > 0;
                let made = runtime.install_macos(&install, free);
                match &made {
                    Ok(needs) => {
                        if let Err(error) = apply_defaults(&install, *needs) {
                            // The machine is fine as the installer left it.
                            tracing::warn!(machine = %install.machine(), %error, "Cannot apply the defaults for new machines");
                        }
                    }
                    Err(error) => {
                        tracing::warn!(machine = %install.machine(), %error, "Cannot make a Mac");
                    }
                }
                install.finish(made.map(|_| ()).map_err(|error| error.to_string()));
            })?;
        Ok(())
    }
}

/// Gives a machine just installed what the person wants new ones to have, as
/// far as this computer can. `needs` is the fewest processors and GB of
/// memory its system runs with.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn apply_defaults(install: &Install, needs: (u16, u16)) -> Result<()> {
    use sheprd_machine_host::{Limits, Patch, store};
    let patch = crate::engine::rules::patch(install.defaults())?;
    if patch == Patch::default() {
        return Ok(());
    }
    store::update_settings_with_guest(install.machine(), |os, current| {
        let limits = Limits::host_for_guest(os);
        let mut settings = patch.apply(current);
        settings.cpus = settings
            .cpus
            .clamp(*limits.cpus.start(), *limits.cpus.end())
            .max(needs.0);
        settings.memory_gib = settings
            .memory_gib
            .clamp(*limits.memory_gib.start(), *limits.memory_gib.end())
            .max(needs.1);
        Ok(settings)
    })?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl Backend for HostBackend {
    fn list_machines(&self) -> Result<Vec<BackendMachine>> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn list_images(&self) -> Result<Vec<ImageInfo>> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn capacity(&self) -> Result<CapacityInfo> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn create_from_image(&self, _name: &Name, _image: &Name) -> Result<()> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn fork_machine(&self, _source: &Name, _name: &Name) -> Result<()> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn delete_machine(&self, _name: &Name) -> Result<()> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn save_image(&self, _machine: &Name, _image: &Name) -> Result<ImageInfo> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn start(&self, _name: &Name) -> Result<MachineState> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn suspend(&self, _name: &Name) -> Result<MachineState> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn stop(&self, _name: &Name, _force: bool) -> Result<MachineState> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn agent_request(&self, _name: &Name, _request: &AgentRequest) -> Result<serde_json::Value> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }

    fn begin_linux_install(&self, _install: Arc<Install>) -> Result<()> {
        Err(Error::Unsupported(
            "Virtual machines require Apple silicon macOS or Linux with KVM".into(),
        ))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn host_capacity(runtime: &PlatformRuntime) -> CapacityInfo {
    let in_use = runtime.live_count();
    // A Mac being installed counts here too: its installer runs it.
    let others = count_host_vm_processes().saturating_sub(in_use);
    CapacityInfo::new(in_use, others, host_slot_limit())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn host_slot_limit() -> u32 {
    #[cfg(target_os = "macos")]
    {
        // Apple Virtualization.framework enforces a 2-macOS-VM limit per Mac.
        2
    }
    #[cfg(target_os = "linux")]
    {
        sheprd_machine_host::Limits::host_kvm_slot_limit(
            sheprd_machine_host::settings::configured_max_active(),
        )
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn count_host_vm_processes() -> u32 {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_exe(UpdateKind::Always),
    );
    let count = system
        .processes()
        .values()
        .filter(|process| {
            process.thread_kind().is_none()
                && process
                    .exe()
                    .and_then(|exe| exe.file_name())
                    .is_some_and(is_vm_process_name)
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[cfg(target_os = "macos")]
fn is_vm_process_name(name: &std::ffi::OsStr) -> bool {
    name == std::ffi::OsStr::new("com.apple.Virtualization.VirtualMachine")
}

#[cfg(target_os = "linux")]
fn is_vm_process_name(name: &std::ffi::OsStr) -> bool {
    ["qemu-system-x86_64", "qemu-system-aarch64", "qemu-kvm"]
        .iter()
        .any(|candidate| name == std::ffi::OsStr::new(candidate))
}
