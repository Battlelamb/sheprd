//! macOS runtime bridge to the per-user `sheprd-vm` XPC service.
//!
//! `sheprd-vm`'s XPC client schedules callbacks on `DispatchQueue::main()`, so
//! `sheprd-machine-broker serve` pumps `NSRunLoop::mainRunLoop()` on the main
//! thread while worker threads submit XPC requests through `dispatch_async`
//! onto the main queue and wait on a one-shot channel.

mod install;

use crate::{Error, Result};
use dispatch2::DispatchQueue;
use sheprd_machine_broker_client::protocol::{MAX_EXEC_TIMEOUT_MS, MachineState};
use sheprd_machine_host::{
    Display, Name,
    configuration::{
        BootFiles, Bundle, FIT_HEIGHT, FIT_WIDTH, LINUX_DEFAULT_HEIGHT, LINUX_DEFAULT_WIDTH,
        mac_address,
    },
    store,
};
use sheprd_machine_protocol::{self as wire, Request as AgentRequest};
use sheprd_vm::{
    client::{Client as VmClient, News},
    protocol::{Boot, Event, Reply as VmReply, Request as VmRequest, Spec, State as VmState},
    service::{self, Service},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

const XPC_TIMEOUT: Duration = Duration::from_secs(30);
const AGENT_SLACK: Duration = Duration::from_secs(20);

thread_local! {
    static XPC_CLIENT: RefCell<Option<VmClient>> = const { RefCell::new(None) };
}

#[derive(Clone)]
pub(super) struct MacosRuntime {
    states: Arc<Mutex<HashMap<String, MachineState>>>,
}

impl MacosRuntime {
    pub(super) fn new() -> Self {
        Self {
            states: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(super) fn states(&self) -> HashMap<String, MachineState> {
        if let Ok(service) = vm_service()
            && service.is_installed()
            && let Ok((VmReply::Hello { machines, .. }, _)) =
                self.xpc_request(VmRequest::Hello, Duration::from_secs(5))
        {
            let mut guard = self
                .states
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.clear();
            for machine in machines {
                guard.insert(machine.name, map_state(machine.state));
            }
            return guard.clone();
        }
        self.states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(super) fn live_count(&self) -> u32 {
        let count = self
            .states()
            .values()
            .filter(|state| state.is_live())
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    pub(super) fn start(&self, name: &Name) -> Result<MachineState> {
        let bundle = Bundle::read(name)?;
        let spec = build_spec(name, &bundle)?;
        ensure_service_installed()?;
        self.xpc_request(VmRequest::Start { spec }, Duration::from_secs(90))?;
        let state = MachineState::Running;
        self.record_state(name.as_str(), state.clone());
        Ok(state)
    }

    pub(super) fn suspend(&self, name: &Name) -> Result<MachineState> {
        self.xpc_request(
            VmRequest::Suspend {
                name: name.as_str().to_owned(),
            },
            Duration::from_secs(90),
        )?;
        let state = MachineState::Stopped;
        self.record_state(name.as_str(), state.clone());
        Ok(state)
    }

    pub(super) fn stop(&self, name: &Name, force: bool) -> Result<MachineState> {
        let request = if force {
            VmRequest::Stop {
                name: name.as_str().to_owned(),
            }
        } else {
            VmRequest::ShutDown {
                name: name.as_str().to_owned(),
            }
        };
        self.xpc_request(request, XPC_TIMEOUT)?;
        let state = MachineState::Stopped;
        self.record_state(name.as_str(), state.clone());
        Ok(state)
    }

    pub(super) fn agent_request(
        &self,
        name: &Name,
        request: &AgentRequest,
    ) -> Result<serde_json::Value> {
        let (_, socket) = self.xpc_request(
            VmRequest::Connect {
                name: name.as_str().to_owned(),
                port: wire::PORT,
            },
            Duration::from_secs(10),
        )?;
        let fd = socket.ok_or_else(|| Error::AgentUnreachable {
            machine: name.as_str().to_owned(),
            reason: "sheprd-vm returned no vsock descriptor".into(),
        })?;
        let stream = UnixStream::from(fd);
        let extra = match request {
            AgentRequest::Exec { timeout_ms, .. } => {
                Duration::from_millis((*timeout_ms).min(MAX_EXEC_TIMEOUT_MS))
            }
            other => other.posting_time(),
        };
        stream.set_read_timeout(Some(extra + AGENT_SLACK))?;
        stream.set_write_timeout(Some(AGENT_SLACK))?;
        let bytes = wire::exchange(&stream, request).map_err(|error| Error::AgentUnreachable {
            machine: name.as_str().to_owned(),
            reason: error.to_string(),
        })?;
        serde_json::from_slice(&bytes).map_err(|error| Error::AgentRefused {
            message: format!("invalid agent JSON reply: {error}"),
        })
    }

    fn record_state(&self, name: &str, state: MachineState) {
        self.states
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(name.to_owned(), state);
    }

    fn xpc_request(
        &self,
        request: VmRequest,
        timeout: Duration,
    ) -> Result<(VmReply, Option<OwnedFd>)> {
        let service = vm_service()?;
        let label = service.label().to_owned();
        let states = Arc::clone(&self.states);
        let (tx, rx) = mpsc::sync_channel::<Result<(VmReply, Option<OwnedFd>)>>(1);

        DispatchQueue::main().exec_async(move || {
            let client = XPC_CLIENT.with(|slot| {
                if let Some(existing) = slot.borrow().clone() {
                    return Ok(existing);
                }
                let states = Arc::clone(&states);
                let opened = VmClient::open(&label, move |news| match news {
                    News::Event {
                        event: Event::Changed { machine },
                        ..
                    } => {
                        states
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .insert(machine.name, map_state(machine.state));
                    }
                    News::Lost { closed } => {
                        if closed {
                            XPC_CLIENT.with(|cell| cell.borrow_mut().take());
                        }
                        states
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .clear();
                    }
                    News::Event { .. } => {}
                })
                .map_err(|error| Error::AgentUnreachable {
                    machine: label.clone(),
                    reason: error.to_string(),
                })?;
                *slot.borrow_mut() = Some(opened.clone());
                Ok(opened)
            });

            match client {
                Ok(client) => client.request(&request, move |answer| {
                    let mapped = answer.map_err(|error| Error::AgentRefused {
                        message: error.to_string(),
                    });
                    let _ = tx.send(mapped);
                }),
                Err(error) => {
                    let _ = tx.send(Err(error));
                }
            }
        });

        rx.recv_timeout(timeout)
            .map_err(|_| Error::AgentUnreachable {
                machine: "sheprd-vm".into(),
                reason: "timed out waiting for sheprd-vm XPC response".into(),
            })?
    }
}

/// The service that runs this computer's machines, set up or not.
pub fn vm_service() -> Result<Service> {
    let root = store::root()?;
    let state_dir = root.parent().ok_or_else(|| {
        Error::InvalidRequest("machine store root has no parent state directory".into())
    })?;
    Service::new(state_dir).map_err(|error| Error::AgentUnreachable {
        machine: "sheprd-vm".into(),
        reason: error.to_string(),
    })
}

fn ensure_service_installed() -> Result<()> {
    let service = vm_service()?;
    if service.is_installed() {
        return Ok(());
    }
    install_service(&service)
}

/// Has launchd know the service as the program that came with this broker.
fn install_service(service: &Service) -> Result<()> {
    let candidate = std::env::current_exe()
        .ok()
        .and_then(|exe| find_vm_program(&exe))
        .or_else(|| {
            let app = PathBuf::from(
                "/Applications/Sheprd.app/Contents/Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm",
            );
            app.is_file().then_some(app)
        })
        .ok_or_else(|| {
            Error::Unsupported(
                "SheprdVM.app helper not found; launch Sheprd.app once to register sheprd-vm"
                    .into(),
            )
        })?;
    service
        .ensure(&candidate)
        .map_err(|error| Error::AgentUnreachable {
            machine: "sheprd-vm".into(),
            reason: error.to_string(),
        })
}

/// Locates `SheprdVM.app/Contents/MacOS/sheprd-vm` relative to `exe`, supporting
/// both top-level bundles (`Sheprd.app/Contents/MacOS/sheprd-machine-broker` or
/// standalone `SheprdVMMenuBar.app/Contents/MacOS/sheprd-vm-menubar`) and the
/// nested helper layout (`Sheprd.app/Contents/Helpers/SheprdVMMenuBar.app/...`).
fn find_vm_program(exe: &std::path::Path) -> Option<PathBuf> {
    if let Some(direct) = service::program(exe).filter(|path| path.is_file()) {
        return Some(direct);
    }
    let enclosing_contents = exe.ancestors().nth(5)?;
    let sibling = enclosing_contents.join("Helpers/SheprdVM.app/Contents/MacOS/sheprd-vm");
    sibling.is_file().then_some(sibling)
}

fn map_state(state: VmState) -> MachineState {
    match state {
        VmState::Starting => MachineState::Starting,
        VmState::Running => MachineState::Running,
        VmState::Saving => MachineState::Saving,
        VmState::Stopped => MachineState::Stopped,
        VmState::Failed { message } => MachineState::Failed { message },
    }
}

fn build_spec(name: &Name, bundle: &Bundle) -> Result<Spec> {
    let capabilities = bundle.capabilities();
    let macos = matches!(bundle.boot, BootFiles::Macos { .. });
    let (width, height) = match bundle.settings.display {
        Display::Fixed { width, height } => (width, height),
        Display::Fit if macos => (FIT_WIDTH, FIT_HEIGHT),
        Display::Fit => (LINUX_DEFAULT_WIDTH, LINUX_DEFAULT_HEIGHT),
    };
    let (identity, boot) = match &bundle.boot {
        BootFiles::Macos {
            hardware,
            identity,
            auxiliary,
            installer,
        } => (
            identity,
            Boot::Macos {
                hardware: hardware.clone(),
                identity: identity.clone(),
                auxiliary: auxiliary.clone(),
                installer: installer.clone(),
            },
        ),
        BootFiles::LinuxEfi {
            identity,
            efi_vars,
            seed_iso,
            serial_log,
        } => (
            identity,
            Boot::LinuxEfi {
                identity: identity.clone(),
                efi_vars: efi_vars.clone(),
                seed_iso: seed_iso.clone(),
                serial_log: serial_log.clone(),
            },
        ),
        BootFiles::Kvm { .. } => {
            return Err(Error::Unsupported(
                "KVM machines cannot run on macOS Virtualization.framework".into(),
            ));
        }
    };
    Ok(Spec {
        name: name.as_str().to_owned(),
        cpus: bundle.settings.cpus,
        memory_gib: bundle.settings.memory_gib,
        width,
        height,
        fit: bundle.settings.display == Display::Fit && capabilities.dynamic_display,
        disk: bundle.disk.clone(),
        mac_address: mac_address(identity),
        boot,
        state_file: capabilities
            .save_restore
            .then(|| bundle.disk.with_file_name(store::STATE)),
        resume: bundle.saved.is_some(),
    })
}

#[cfg(test)]
mod tests;
